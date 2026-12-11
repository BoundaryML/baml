//! Deterministic reachability analysis, nested lambda flattening, and static
//! literal/type/hook discovery for a [`LinkedMirProgram`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use baml_base::RustDirective;
use baml_bcu::{
    FuncId, FuncKey, GlobalId, LocalClassDecl, LocalTypeDecl, RustFnMeta, TypeDefId, WellKnownType,
    mangle_rust_free_fn, mangle_rust_method,
    mir::{
        AggregateKind, AllocHeapOp, BinOp, CallHeapOp, Constant, FallibleHeapOp,
        InPlaceMutAllocHeapOp, InPlaceMutHeapOp, InlineHeapOp, IntrinsicOp, Local, MirFunction,
        MirFunctionBody, MirFunctionKind, Operand, OperandKind, Place, PureHeapOp, RealizedTy,
        RuntimeTy, Rvalue, StatementKind, SuspendHeapOp, SwitchKey, Terminator, TyTemplate,
        TypeTest,
    },
};
use baml_mir_linker::{LinkedMirProgram, PackageKind};
use baml_type::{Literal, StructuralInterface};
use bex2_abi::WellKnownClass;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::CompileRoots;

/// Dense identifier for every compiled function (top-level MIR bytecode
/// function or flattened nested lambda) in the output object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct CompiledFuncId(pub u32);

impl CompiledFuncId {
    #[inline]
    pub(crate) const fn as_usize(self) -> usize {
        self.0 as usize
    }
}

/// Canonical, discovery-order-independent identity of a compiled MIR function.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum CompiledFuncKey {
    /// A top-level module function in `program.funcs`.
    TopLevel(FuncId),
    /// A nested lambda inside `root` addressed by its index chain `path`.
    Lambda { root: FuncId, path: Vec<usize> },
}

/// Call-boundary ABI representation for a single parameter or return value on
/// an internal `CallConv::Tail` BAML function.
///
/// Inside every function body, MIR locals ALWAYS remain uniform GC-tracked
/// `I128` `Value`s; scalar unboxing happens strictly at the call boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallValAbi {
    Boxed,
    Int,
    Float,
    Bool,
}

/// Resolved metadata for a single compiled function.
#[derive(Debug, Clone)]
pub(crate) struct CompiledFuncSpec {
    pub id: CompiledFuncId,
    pub key: CompiledFuncKey,
    pub symbol_name: String,
    pub display_name: String,
    pub is_closure: bool,
    pub type_arity: usize,
    pub required_incoming_type_args: usize,
    pub body_required_type_args: u16,
    pub arity: usize,
    pub param_abis: Vec<CallValAbi>,
    pub ret_abi: CallValAbi,
    pub can_throw: bool,
    pub block_count: usize,
    pub stmt_count: usize,
}

impl CompiledFuncSpec {
    /// Returns `true` if all parameters of this function fit in argument
    /// registers under Cranelift `CallConv::Tail` on both `AArch64` (`x2..x7`,
    /// `v0..v7`) and `x86_64` (`rdi/rsi/rdx/rcx/r8/r9`, `xmm0..xmm7`).
    ///
    /// When both caller and callee fit in registers (zero stack arguments),
    /// Cranelift keeps `incoming_args_size == tail_args_size == 0`, so
    /// `return_call` never adjusts `fp` or shifts `caller_sp`, preserving the
    /// `fp + 2 * WORD_SIZE == caller_sp` GC stack-walk invariant.
    pub(crate) fn fits_in_tail_call_regs(&self) -> bool {
        let mut int_slots = usize::from(self.is_closure) + self.type_arity * 2;
        let mut float_slots = 0usize;
        for &abi in &self.param_abis {
            match abi {
                CallValAbi::Boxed => int_slots += 2,
                CallValAbi::Int | CallValAbi::Bool => int_slots += 1,
                CallValAbi::Float => float_slots += 1,
            }
        }
        int_slots <= 6 && float_slots <= 8
    }

    /// Look up the [`MirFunction`] for this spec inside `program`.
    pub(crate) fn mir_func<'a>(&self, program: &'a LinkedMirProgram) -> &'a MirFunction {
        match &self.key {
            CompiledFuncKey::TopLevel(fid) => &program.func(*fid).1.body,
            CompiledFuncKey::Lambda { root, path } => {
                let mut f = &program.func(*root).1.body;
                for &idx in path {
                    f = &f.lambdas[idx];
                }
                f
            }
        }
    }

    /// Look up the [`MirFunctionBody`] for this spec (always `Bytecode`).
    pub(crate) fn mir_body<'a>(&self, program: &'a LinkedMirProgram) -> &'a MirFunctionBody {
        match &self.mir_func(program).kind {
            MirFunctionKind::Bytecode(body) => body,
            MirFunctionKind::Builtin { .. } => {
                unreachable!("CompiledFuncSpec only wraps Bytecode MIR functions")
            }
        }
    }
}

/// Custom runtime hook functions discovered on a reachable class.
#[derive(Debug, Clone, Default)]
pub(crate) struct ClassHooks {
    pub from_json: Option<FuncId>,
    pub to_json: Option<FuncId>,
    pub eq: Option<FuncId>,
    pub hash: Option<FuncId>,
    pub to_string: Option<FuncId>,
    pub cleanup: Option<FuncId>,
}

/// Canonical deduplicated key for a static [`bex2_heap_types::TypeObject`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum TypeKey {
    Null,
    Bool,
    Int,
    Float,
    String,
    Bytes,
    Bigint,
    Class(TypeDefId, Vec<TypeKey>),
    Enum(TypeDefId),
    EnumVariant(TypeDefId, String),
    Interface(TypeDefId, Vec<TypeKey>, Vec<(String, TypeKey)>),
    TypeAlias(TypeDefId),
    Array(Box<TypeKey>),
    Map(Box<TypeKey>, Box<TypeKey>),
    Tuple(Vec<TypeKey>),
    Optional(Box<TypeKey>),
    Union(Vec<TypeKey>),
    LiteralInt(i64),
    LiteralBool(bool),
    LiteralString(String),
    LiteralFloat(u64),
    LiteralBigint(String),
    Function(
        Vec<(Option<String>, TypeKey, baml_type::FunctionParamMode)>,
        Box<TypeKey>,
        Box<TypeKey>,
    ),
    Future(Box<TypeKey>, Box<TypeKey>),
    Resource,
    PromptAst,
    Unknown,
    Never,
    Type,
    TypeArgRef(u32),
    AssociatedTypeProjection {
        base: Box<TypeKey>,
        iface: TypeDefId,
        iface_args: Vec<TypeKey>,
        iface_assoc: Vec<(String, TypeKey)>,
        member: String,
    },
}

/// Resolved well-known `baml.*` concurrency nominal types (when present in the
/// linked program and reachable).
#[derive(Debug, Clone, Default)]
pub(crate) struct ConcurrencyTypes {
    pub plan_class: Option<TypeDefId>,
    pub future_state_enum: Option<TypeDefId>,
    pub cancel_token_class: Option<TypeDefId>,
    pub semaphore_class: Option<TypeDefId>,
    pub permit_class: Option<TypeDefId>,
}

/// BCU-identity table of all 23 well-known `baml.*` classes and `baml.ops.Ordering`
/// discovered exclusively from `PackageKind::Language(LangPackage::Baml)`.
#[derive(Debug, Clone)]
pub(crate) struct WellKnownTypes {
    pub classes: [Option<TypeDefId>; WellKnownClass::COUNT],
    pub ordering_enum: Option<TypeDefId>,
}

impl Default for WellKnownTypes {
    fn default() -> Self {
        Self {
            classes: [None; WellKnownClass::COUNT],
            ordering_enum: None,
        }
    }
}

/// Resolved well-known `baml.ops.*` and `baml.hash.*` types discovered during
/// reachability (`CompareStructuralDefault`, `HashStructuralDefault`, `DispatchBinaryOp`).
#[derive(Debug, Clone, Default)]
pub(crate) struct OpsTypes {
    pub ordering_enum: Option<TypeDefId>,
    pub compare_iface: Option<TypeDefId>,
    pub equals_iface: Option<TypeDefId>,
    pub hasher_iface: Option<TypeDefId>,
    pub default_hasher_class: Option<TypeDefId>,
    pub default_hasher_new: Option<FuncId>,
    pub default_hasher_write: Option<FuncId>,
    pub default_hasher_finish: Option<FuncId>,
    /// `[Add, Subtract, Multiply, Divide, Remainder, BitAnd, BitOr, BitXor, ShiftLeft, ShiftRight]`.
    pub binary_op_ifaces: [Option<TypeDefId>; 10],
}

/// Builtin symbol name passed to `baml_rt_unimplemented_native_stdlib` for
/// unimplemented non-BEP-092 builtins (the runtime adds the prefix).
pub(crate) fn unimplemented_builtin_symbol(native_key: Option<&str>) -> &str {
    native_key.unwrap_or("<unknown>")
}

/// Method names on `baml.ops.{Add..ShiftRight}` indexed by `op_tag` (`0..10`).
const BINARY_OP_METHOD_NAMES: [&str; 10] = [
    "add", "sub", "mul", "div", "rem", "bit_and", "bit_or", "bit_xor", "shl", "shr",
];

/// Async I/O stdlib crates that link `bex2_netpoll` / `bex2_blocking` / `bex2_async_io`
/// (and OS networking/crypto libs). Pure-compute binaries link none of these.
const ASYNC_IO_STD_CRATES: &[&str] = &["std_fs", "std_http", "std_net", "std_process", "std_ws"];

/// Effective `rust "<crate>"` name for a `rust function`, inheriting from an
/// enclosing `rust "<crate>" class` when omitted on the method itself.
fn effective_rust_crate<'a>(
    program: &'a LinkedMirProgram,
    lf: &baml_bcu::LocalFunc,
    rust_meta: &'a baml_bcu::RustFnMeta,
) -> Option<&'a str> {
    rust_meta.crate_name.as_deref().or_else(|| {
        if let FuncKey::Method { class, .. } = &lf.key
            && let LocalTypeDecl::Class(cls) = &program.type_def(*class).1.decl
        {
            cls.rust.as_ref().and_then(|r| r.crate_name.as_deref())
        } else {
            None
        }
    })
}

/// Returns `true` if `(pkg_idx, lf)` is the `reflect.call_any` builtin function,
/// which is lowered natively by Cranelift (`lower_reflect_call_any`) rather than
/// dispatched through a BEP-092 C-ABI symbol or treated as an unimplemented builtin.
pub(crate) fn is_reflect_call_any_func(
    program: &LinkedMirProgram,
    pkg_idx: baml_mir_linker::PackageIdx,
    lf: &baml_bcu::LocalFunc,
) -> bool {
    matches!(
        program.package(pkg_idx).kind,
        PackageKind::Language(baml_base::LangPackage::Reflect)
    ) && matches!(
        &lf.key,
        FuncKey::Free(ln) if ln.namespace().is_empty() && ln.name().as_str() == "call_any"
    )
}

/// How a `MirFunctionKind::Builtin { rust: Some(..), .. }` dispatches in native AOT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bep092Dispatch<'a> {
    /// Handled by runtime intrinsics or unimplemented language-package builtins.
    NotBep092,
    /// Lowered directly by Cranelift as a native intrinsic (e.g. `reflect.call_any`);
    /// never classified as unimplemented and has no BEP-092 C-ABI symbol.
    NativeIntrinsic,
    /// BEP-092 C-ABI symbol exported directly by `bex2_runtime`.
    RuntimeBuiltin,
    /// BEP-092 C-ABI symbol exported by a separate `lib<crate>.a` archive.
    ExternalCrate(&'a str),
}

fn classify_bep092_dispatch<'a>(
    program: &'a LinkedMirProgram,
    pkg_idx: baml_mir_linker::PackageIdx,
    lf: &baml_bcu::LocalFunc,
    rust_meta: &'a baml_bcu::RustFnMeta,
) -> Bep092Dispatch<'a> {
    let pkg = program.package(pkg_idx);
    let crate_opt = effective_rust_crate(program, lf, rust_meta);
    match pkg.kind {
        PackageKind::Ordinary => Bep092Dispatch::ExternalCrate(crate_opt.unwrap_or("default")),
        PackageKind::Language(lang) => match crate_opt {
            Some("baml_runtime") => Bep092Dispatch::NotBep092,
            Some(name) => Bep092Dispatch::ExternalCrate(name),
            None => {
                if lang == baml_base::LangPackage::Reflect {
                    match &lf.key {
                        FuncKey::Method { class, name } => {
                            let (_, td) = program.type_def(*class);
                            let ns: Vec<&str> =
                                td.namespace.iter().map(baml_base::Name::as_str).collect();
                            let supported = matches!(
                                (ns.as_slice(), td.name.as_str()),
                                (
                                    [],
                                    "Type"
                                        | "Class"
                                        | "Enum"
                                        | "Union"
                                        | "Literal"
                                        | "Array"
                                        | "Map"
                                        | "Interface"
                                        | "Primitive"
                                        | "Function"
                                        | "Tuple"
                                )
                            ) || (ns.is_empty()
                                && td.name.as_str() == "Package"
                                && !matches!(name.as_str(), "_compile" | "_finish"));
                            if supported {
                                Bep092Dispatch::RuntimeBuiltin
                            } else {
                                Bep092Dispatch::NotBep092
                            }
                        }
                        FuncKey::Free(ln)
                            if ln.namespace().is_empty() && ln.name().as_str() == "call_any" =>
                        {
                            Bep092Dispatch::NativeIntrinsic
                        }
                        FuncKey::Free(ln)
                            if ln.namespace().is_empty()
                                && matches!(ln.name().as_str(), "signature" | "_render_cause") =>
                        {
                            Bep092Dispatch::RuntimeBuiltin
                        }
                        _ => Bep092Dispatch::NotBep092,
                    }
                } else {
                    Bep092Dispatch::NotBep092
                }
            }
        },
    }
}

/// Scalar C-ABI type for BEP-092 bare-scalar `rust function` calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Bep092ScalarKind {
    Int,
    Float,
    Bool,
    Null,
}

/// Resolved BEP-092 C-ABI calling convention for a reachable `rust function`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Bep092CallAbi {
    /// Direct unboxed C call:
    /// - `catch_unwind == false` (stdlib): `extern "C" fn(arg_0: i64/f64/bool, ...) -> i64/f64/bool/()`,
    ///   with no `BamlCtx`, no anchor stub, and no exception check.
    /// - `catch_unwind == true` (non-stdlib): `extern "C" fn(ctx: *mut OSWorker, arg_0: i64/f64/bool, ...) -> i64/f64/bool/()`,
    ///   anchored so `catch_bare_scalar` can raise `UserPanic`, with caller checking `pending_exception`.
    BareScalar {
        params: Vec<Bep092ScalarKind>,
        ret: Bep092ScalarKind,
        catch_unwind: bool,
    },
    /// Marshaled owned sync or `//rust:gc` sync:
    /// `extern "C" fn(ctx: *mut OSWorker, argv: *const Value, out: *mut Value)`.
    /// `argv` layout is strictly `[args..., type_args...]`.
    MarshaledSync { type_arity: usize },
    /// `//rust:async` or `//rust:gc + //rust:async`:
    /// `extern "C" fn(ctx: *mut OSWorker, argv: *const Value) -> *mut c_void`.
    /// Returns a `NativeAsyncOp` pointer driven by `baml_native_rt_async_poll` + `baml_rt_io_wait`.
    Async { type_arity: usize },
}

/// Resolved metadata for a reachable BEP-092 `rust function`.
#[derive(Debug, Clone)]
pub(crate) struct Bep092RustFnSpec {
    pub fid: FuncId,
    pub symbol_name: String,
    pub abi: Bep092CallAbi,
}

/// Complete deterministic reachability result consumed by `.rodata` emission,
/// trampoline generation, and parallel Cranelift codegen.
#[derive(Debug)]
pub(crate) struct ReachableSet {
    /// All reachable bytecode functions (top-level + flattened lambdas), sorted
    /// deterministically by [`CompiledFuncKey`].
    pub funcs: Vec<CompiledFuncSpec>,
    pub func_id_map: FxHashMap<CompiledFuncKey, CompiledFuncId>,
    pub top_level_funcs: FxHashMap<FuncId, CompiledFuncId>,

    /// Reachable BEP-092 `rust function`s (sorted deterministically by `FuncId`).
    pub bep092_rust_fns: Vec<Bep092RustFnSpec>,
    pub bep092_rust_fn_map: FxHashMap<FuncId, usize>,
    /// Reachable BEP-092 `rust function`s whose `FuncKey` could not be mapped
    /// to a C symbol (e.g. an impl or interface default method); lowering turns
    /// calls to these into a typed `UnsupportedMir` compile error (`NB-71`).
    pub unmapped_bep092_rust_fns: FxHashSet<FuncId>,
    /// `true` iff any reachable BEP-092 `rust function` is `//rust:async`.
    pub needs_native_async: bool,

    /// Reachable functions that need a uniform C-ABI `TrampolineFn` wrapper.
    pub trampoline_funcs: Vec<CompiledFuncId>,
    /// Reachable top-level functions referenced as first-class values
    /// (`Constant::Function` / `Constant::GenericFunction`), needing static
    /// `RawFunctionObject` descriptors.
    pub raw_func_values: Vec<FuncId>,

    /// Sorted reachable nominal type definitions (`Class`, `Enum`, `Interface`).
    pub types: Vec<TypeDefId>,
    /// Well-known `baml.*` concurrency types discovered during reachability.
    pub concurrency_types: ConcurrencyTypes,
    /// BCU-identity well-known `baml.*` classes and `baml.ops.Ordering`.
    pub well_known: WellKnownTypes,
    /// Well-known `baml.ops.*` / `baml.hash.*` types discovered during reachability.
    pub ops_types: OpsTypes,
    /// `true` iff any reachable stdlib `rust "<crate>"` function requires an async I/O stdlib crate.
    pub needs_io_runtime: bool,
    /// Sorted set of stdlib BEP-092 `rust "<crate>"` crate names referenced by
    /// reachable stdlib `rust function`s.
    pub needed_rust_crates: BTreeSet<String>,
    /// Sorted list of all reachable BEP-092 `rust "<crate>"` targets (stdlib and user).
    pub needed_rust_crate_targets: Vec<crate::NeededRustCrate>,
    /// Custom hooks (`FromJson`, `ToJson`, `Equals`, `ToString`, `cleanup`)
    /// resolved per reachable class.
    pub class_hooks: FxHashMap<TypeDefId, ClassHooks>,
    /// Indices into `program.impl_rules` per reachable interface, sorted.
    pub interface_rules: FxHashMap<TypeDefId, Vec<usize>>,

    /// Package `$init` functions to run in exact `program.init_order`.
    pub init_funcs: Vec<FuncId>,

    /// Sorted deduplicated static string literals (`SmallStringObject` in `.rodata`
    /// for `<= 29` bytes, `StringObject` via `StaticProgramMetadata::strings` otherwise).
    pub strings: Vec<String>,
    pub string_map: FxHashMap<String, usize>,

    /// Sorted deduplicated raw byte blobs in `.rodata` (runtime panic messages and
    /// `Rvalue::Uint8Array` literals).
    pub raw_bytes: Vec<Vec<u8>>,
    pub raw_bytes_map: FxHashMap<Vec<u8>, usize>,

    /// Sorted deduplicated static [`TypeObject`] keys.
    pub static_types: Vec<TypeKey>,
    pub static_type_map: FxHashMap<TypeKey, usize>,
}

impl ReachableSet {
    pub(crate) fn string_index(&self, s: &str) -> usize {
        self.string_map[s]
    }

    pub(crate) fn raw_bytes_index(&self, bytes: &[u8]) -> usize {
        self.raw_bytes_map[bytes]
    }

    pub(crate) fn try_raw_bytes_index(&self, bytes: &[u8]) -> Option<usize> {
        self.raw_bytes_map.get(bytes).copied()
    }

    pub(crate) fn type_index(&self, key: &TypeKey) -> usize {
        self.static_type_map[key]
    }

    pub(crate) fn compiled_func_id(&self, fid: FuncId) -> Option<CompiledFuncId> {
        self.top_level_funcs.get(&fid).copied()
    }

    pub(crate) fn lambda_func_id(&self, root: FuncId, path: &[usize]) -> Option<CompiledFuncId> {
        self.func_id_map
            .get(&CompiledFuncKey::Lambda {
                root,
                path: path.to_vec(),
            })
            .copied()
    }
}

/// Computes the deterministic reachable closure of `program` from `roots`.
pub(crate) fn analyze(program: &LinkedMirProgram, roots: &CompileRoots) -> ReachableSet {
    let mut state = ReachState::new(program);

    // Always include `Unknown` so structural fallback rules and untyped containers have a descriptor.
    state.register_type_key(&TypeKey::Unknown);

    // Unconditionally enqueue all 19 core panic, error, and catch-context classes
    // whenever `LangPackage::Baml` is present in the linked program.
    for &wk in WellKnownClass::CORE_PANIC_AND_ERROR {
        if let Some(tid) = state.well_known.classes[wk.index()] {
            state.enqueue_type(tid);
        }
    }

    // 1. Seed from explicit compile roots.
    for &fid in &roots.funcs {
        state.enqueue_func(fid);
        state.mark_needs_trampoline_top(fid);
        state.raw_func_values.insert(fid);
    }
    for &tid in &roots.types {
        state.enqueue_type(tid);
    }
    for &gid in &roots.globals {
        state.enqueue_global(gid);
    }

    // 2. Seed all `$init` functions in `program.init_order`.
    let mut init_funcs = Vec::new();
    for &pkg_idx in &program.init_order {
        let pkg = program.package(pkg_idx);
        if let Some(init_fn) = pkg.init_func {
            init_funcs.push(init_fn);
            state.enqueue_func(init_fn);
        }
    }

    // 3. Fixed-point reachability traversal.
    state.run_worklist();

    // 3b. If any package had its exports seeded for reflection (`reflect.Package.root()`
    //     or `reflect.Package.current()`), include its `test_init` (if any) in `init_funcs`
    //     so `$tests` globals are populated before `testing.registry()` / `Package.globals()`.
    let mut added_test_init = false;
    for &pkg_idx in &program.init_order {
        if state.seeded_packages.contains(&pkg_idx)
            && let Some(test_init) = program.package(pkg_idx).test_init
            && !init_funcs.contains(&test_init)
        {
            init_funcs.push(test_init);
            state.enqueue_func(test_init);
            added_test_init = true;
        }
    }
    if added_test_init {
        state.run_worklist();
    }

    // 4. Finalize deterministic sorted tables.
    state.finish(init_funcs)
}

/// Converts a [`TyTemplate`] into its canonical [`TypeKey`].
/// Compact binary encoding of a [`baml_type::CallLayout`] stored in `.rodata`
/// for runtime `baml_rt_call_value_prepare` argument remapping:
/// `[u32 count LE][for each slot: 0u8 (None) | 1u8 + u32 len LE + UTF-8 bytes]`.
pub(crate) fn encode_call_layout(layout: &baml_type::CallLayout) -> Vec<u8> {
    let mut out = Vec::new();
    let count = u32::try_from(layout.0.len()).expect("CallLayout slot count fits u32");
    out.extend_from_slice(&count.to_le_bytes());
    for slot in &layout.0 {
        match slot {
            None => out.push(0),
            Some(name) => {
                out.push(1);
                let bytes = name.as_str().as_bytes();
                let len = u32::try_from(bytes.len()).expect("CallLayout param name fits u32");
                out.extend_from_slice(&len.to_le_bytes());
                out.extend_from_slice(bytes);
            }
        }
    }
    out
}

pub(crate) fn template_to_type_key(_program: &LinkedMirProgram, ty: &TyTemplate) -> TypeKey {
    template_to_type_key_inner(ty)
}

/// Converts a [`RuntimeTy`] into its canonical [`TypeKey`].
pub(crate) fn runtime_ty_to_type_key(_program: &LinkedMirProgram, ty: &RuntimeTy) -> TypeKey {
    runtime_ty_to_type_key_inner(ty)
}

/// Converts a [`RealizedTy`] into its canonical [`TypeKey`].
pub(crate) fn realized_ty_to_type_key(_program: &LinkedMirProgram, ty: &RealizedTy) -> TypeKey {
    realized_ty_to_type_key_inner(ty)
}

fn push_flattened_member(member: TypeKey, has_null: &mut bool, non_null: &mut Vec<TypeKey>) {
    match member {
        TypeKey::Null => *has_null = true,
        TypeKey::Optional(inner) => {
            *has_null = true;
            push_flattened_member(*inner, has_null, non_null);
        }
        TypeKey::Union(sub) => {
            for s in sub {
                push_flattened_member(s, has_null, non_null);
            }
        }
        other => non_null.push(other),
    }
}

fn normalize_union_keys(mut members: Vec<TypeKey>) -> TypeKey {
    let mut has_null = false;
    let mut non_null = Vec::with_capacity(members.len());
    for m in members.drain(..) {
        push_flattened_member(m, &mut has_null, &mut non_null);
    }
    // Deduplicate while preserving order.
    let mut deduped = Vec::with_capacity(non_null.len());
    for m in non_null {
        if !deduped.contains(&m) {
            deduped.push(m);
        }
    }
    if has_null {
        match deduped.len() {
            0 => TypeKey::Null,
            1 => TypeKey::Optional(Box::new(deduped.pop().expect("len == 1"))),
            _ => {
                deduped.push(TypeKey::Null);
                TypeKey::Union(deduped)
            }
        }
    } else {
        match deduped.len() {
            0 => TypeKey::Never,
            1 => deduped.pop().expect("len == 1"),
            _ => TypeKey::Union(deduped),
        }
    }
}

pub(crate) fn template_is_parametric(ty: &TyTemplate) -> bool {
    match ty {
        TyTemplate::TypeArgRef(_) | TyTemplate::AssociatedTypeProjection { .. } => true,
        TyTemplate::Class(_, args) => args.iter().any(template_is_parametric),
        TyTemplate::Interface(_, args, assoc) => {
            args.iter().any(template_is_parametric)
                || assoc.iter().any(|(_, t)| template_is_parametric(t))
        }
        TyTemplate::List(inner) => template_is_parametric(inner),
        TyTemplate::Map { key, value } => {
            template_is_parametric(key) || template_is_parametric(value)
        }
        TyTemplate::Tuple(elems) | TyTemplate::Union(elems) => {
            elems.iter().any(template_is_parametric)
        }
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => {
            params.iter().any(|p| template_is_parametric(&p.ty))
                || template_is_parametric(ret)
                || template_is_parametric(throws)
        }
        TyTemplate::Future(ok, err) => template_is_parametric(ok) || template_is_parametric(err),
        _ => false,
    }
}

fn max_type_arg_slot_below(ty: &TyTemplate, limit: usize) -> usize {
    match ty {
        TyTemplate::TypeArgRef(slot) => {
            let idx = *slot as usize;
            if idx < limit { idx + 1 } else { 0 }
        }
        TyTemplate::Class(_, args) => args
            .iter()
            .map(|a| max_type_arg_slot_below(a, limit))
            .max()
            .unwrap_or(0),
        TyTemplate::Interface(_, args, assoc) => args
            .iter()
            .map(|a| max_type_arg_slot_below(a, limit))
            .chain(assoc.iter().map(|(_, t)| max_type_arg_slot_below(t, limit)))
            .max()
            .unwrap_or(0),
        TyTemplate::List(inner) => max_type_arg_slot_below(inner, limit),
        TyTemplate::Map { key, value } => {
            max_type_arg_slot_below(key, limit).max(max_type_arg_slot_below(value, limit))
        }
        TyTemplate::Tuple(elems) | TyTemplate::Union(elems) => elems
            .iter()
            .map(|e| max_type_arg_slot_below(e, limit))
            .max()
            .unwrap_or(0),
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => params
            .iter()
            .map(|p| max_type_arg_slot_below(&p.ty, limit))
            .max()
            .unwrap_or(0)
            .max(max_type_arg_slot_below(ret, limit))
            .max(max_type_arg_slot_below(throws, limit)),
        TyTemplate::Future(ok, err) => {
            max_type_arg_slot_below(ok, limit).max(max_type_arg_slot_below(err, limit))
        }
        TyTemplate::AssociatedTypeProjection {
            base, interface, ..
        } => max_type_arg_slot_below(base, limit)
            .max(
                interface
                    .generics
                    .iter()
                    .map(|g| max_type_arg_slot_below(g, limit))
                    .max()
                    .unwrap_or(0),
            )
            .max(
                interface
                    .associated_types
                    .iter()
                    .map(|(_, t)| max_type_arg_slot_below(t, limit))
                    .max()
                    .unwrap_or(0),
            ),
        TyTemplate::Null
        | TyTemplate::Bool
        | TyTemplate::Int
        | TyTemplate::Float
        | TyTemplate::String
        | TyTemplate::Uint8Array
        | TyTemplate::Bigint
        | TyTemplate::Literal(_, _)
        | TyTemplate::Enum(_)
        | TyTemplate::EnumVariant(_, _)
        | TyTemplate::TypeAlias(_)
        | TyTemplate::Resource
        | TyTemplate::PromptAst
        | TyTemplate::Type
        | TyTemplate::Never
        | TyTemplate::Unknown => 0,
    }
}

fn for_each_iface_template(
    iface: &baml_bcu::mir::TyTemplateInterface,
    f: &mut impl FnMut(&TyTemplate),
) {
    for g in &iface.generics {
        f(g);
    }
    for (_, t) in &iface.associated_types {
        f(t);
    }
}

fn for_each_type_test_template(test: &TypeTest, f: &mut impl FnMut(&TyTemplate)) {
    match test {
        TypeTest::Template(t) => f(t),
        TypeTest::Class { args, .. } => {
            for a in args {
                f(a);
            }
        }
        TypeTest::Enum(_) => {}
    }
}

/// Returns the list element [`TyTemplate`] for a statement assignment destination
/// when the destination is a local or captured cell typed as `T[]`.
///
/// Explicitly ignores `Place::Field` because class field declarations carry
/// unsubstituted class `TypeVar`s that do not live in the enclosing function's
/// `type_param_names`. Shared by reachability (`for_each_body_template`) and
/// lowering (`eval_dest_list_elem_type_val`) so both always agree.
pub(crate) fn dest_list_elem_template(
    body: &MirFunctionBody,
    destination: &Place,
    type_param_names: &[String],
) -> Option<TyTemplate> {
    let local_ty = match destination {
        Place::Local(l) => body.locals.get(l.0).map(|ld| &ld.ty),
        Place::Deref(baml_bcu::mir::CellId::Local(l)) => body.locals.get(l.0).map(|ld| &ld.ty),
        Place::Deref(baml_bcu::mir::CellId::Capture(idx)) => {
            body.captures.get(*idx).and_then(Option::as_ref)
        }
        _ => None,
    }?;
    let RuntimeTy::List(elem) = local_ty else {
        return None;
    };
    Some(runtime_ty_to_template(elem, type_param_names))
}

pub(crate) fn runtime_ty_to_template(ty: &RuntimeTy, type_param_names: &[String]) -> TyTemplate {
    match ty {
        RuntimeTy::Null => TyTemplate::Null,
        RuntimeTy::Bool => TyTemplate::Bool,
        RuntimeTy::Int => TyTemplate::Int,
        RuntimeTy::Float => TyTemplate::Float,
        RuntimeTy::String => TyTemplate::String,
        RuntimeTy::Uint8Array => TyTemplate::Uint8Array,
        RuntimeTy::Bigint => TyTemplate::Bigint,
        RuntimeTy::Literal(lit, freshness) => TyTemplate::Literal(lit.clone(), *freshness),
        RuntimeTy::Class(id, args) => TyTemplate::Class(
            *id,
            args.iter()
                .map(|a| runtime_ty_to_template(a, type_param_names))
                .collect(),
        ),
        RuntimeTy::Enum(id) => TyTemplate::Enum(*id),
        RuntimeTy::EnumVariant(id, v) => TyTemplate::EnumVariant(*id, v.clone()),
        RuntimeTy::Interface(id, args, assoc) => TyTemplate::Interface(
            *id,
            args.iter()
                .map(|a| runtime_ty_to_template(a, type_param_names))
                .collect(),
            assoc
                .iter()
                .map(|(n, t)| (n.clone(), runtime_ty_to_template(t, type_param_names)))
                .collect(),
        ),
        RuntimeTy::List(inner) => {
            TyTemplate::List(Box::new(runtime_ty_to_template(inner, type_param_names)))
        }
        RuntimeTy::Map { key, value } => TyTemplate::Map {
            key: Box::new(runtime_ty_to_template(key, type_param_names)),
            value: Box::new(runtime_ty_to_template(value, type_param_names)),
        },
        RuntimeTy::Tuple(elems) => TyTemplate::Tuple(
            elems
                .iter()
                .map(|e| runtime_ty_to_template(e, type_param_names))
                .collect(),
        ),
        RuntimeTy::Union(members) => TyTemplate::Union(
            members
                .iter()
                .map(|m| runtime_ty_to_template(m, type_param_names))
                .collect(),
        ),
        RuntimeTy::Function {
            params,
            ret,
            throws,
        } => TyTemplate::Function {
            params: params
                .iter()
                .map(|p| baml_type::TyTemplateFunctionParamTy {
                    name: p.name.clone(),
                    ty: runtime_ty_to_template(&p.ty, type_param_names),
                    mode: p.mode,
                })
                .collect(),
            ret: Box::new(runtime_ty_to_template(ret, type_param_names)),
            throws: Box::new(runtime_ty_to_template(throws, type_param_names)),
        },
        RuntimeTy::Future(ok, err) => TyTemplate::Future(
            Box::new(runtime_ty_to_template(ok, type_param_names)),
            Box::new(runtime_ty_to_template(err, type_param_names)),
        ),
        RuntimeTy::TypeAlias(id) => TyTemplate::TypeAlias(*id),
        RuntimeTy::Type => TyTemplate::Type,
        RuntimeTy::Resource => TyTemplate::Resource,
        RuntimeTy::PromptAst => TyTemplate::PromptAst,
        RuntimeTy::Never => TyTemplate::Never,
        RuntimeTy::TypeVar(p) if !p.is_scoped() => type_param_names
            .iter()
            .position(|n| n.as_str() == p.name().as_str())
            .and_then(|idx| u32::try_from(idx).ok())
            .map_or(TyTemplate::Unknown, TyTemplate::TypeArgRef),
        RuntimeTy::TypeVar(_) | RuntimeTy::AssociatedTypeProjection { .. } | RuntimeTy::Unknown => {
            TyTemplate::Unknown
        }
    }
}

fn for_each_body_template(
    body: &MirFunctionBody,
    type_param_names: &[String],
    f: &mut impl FnMut(&TyTemplate),
) {
    for bb in &body.blocks {
        for stmt in &bb.statements {
            match &stmt.kind {
                StatementKind::Assign { destination, value } => match value {
                    Rvalue::LoadType { template: t, .. } | Rvalue::Array(t, _) => f(t),
                    Rvalue::Map(k, v, _) => {
                        f(k);
                        f(v);
                    }
                    Rvalue::Aggregate { kind, .. } => match kind {
                        AggregateKind::Class {
                            type_arg_templates, ..
                        } => {
                            for t in type_arg_templates {
                                f(t);
                            }
                        }
                        AggregateKind::Tuple { element_templates } => {
                            for t in element_templates {
                                f(t);
                            }
                        }
                        AggregateKind::Array => {
                            if let Some(elem) =
                                dest_list_elem_template(body, destination, type_param_names)
                            {
                                f(&elem);
                            }
                        }
                    },
                    Rvalue::Heap {
                        op: InlineHeapOp::Alloc(AllocHeapOp::ArrayFilled),
                        ..
                    } => {
                        if let Some(elem) =
                            dest_list_elem_template(body, destination, type_param_names)
                        {
                            f(&elem);
                        }
                    }
                    Rvalue::MakeClosure {
                        type_arg_templates, ..
                    }
                    | Rvalue::MakeGenericFunction {
                        type_arg_templates, ..
                    }
                    | Rvalue::MakeGenericFunctionFromValue {
                        type_arg_templates, ..
                    } => {
                        for t in type_arg_templates {
                            f(t);
                        }
                    }
                    Rvalue::MakeBoundMethod { frame, .. } => {
                        if let baml_bcu::mir::BoundFrame::Explicit(templates) = frame {
                            for t in templates {
                                f(t);
                            }
                        }
                    }
                    Rvalue::MakeVirtualBoundMethod {
                        iface, type_args, ..
                    } => {
                        for_each_iface_template(iface, f);
                        for t in type_args {
                            f(t);
                        }
                    }
                    Rvalue::MakeVirtualFunction { self_ty, iface, .. } => {
                        f(self_ty);
                        for_each_iface_template(iface, f);
                    }
                    Rvalue::VirtualFieldAccess { iface, .. } => {
                        for_each_iface_template(iface, f);
                    }
                    Rvalue::SatisfiesBound { bound, .. } => {
                        for_each_iface_template(bound, f);
                    }
                    Rvalue::IsType { test, .. } => for_each_type_test_template(test, f),
                    Rvalue::TraceHookSettings { .. }
                    | Rvalue::Use(_)
                    | Rvalue::Narrow(_)
                    | Rvalue::Widen(_)
                    | Rvalue::IsOmitted(_)
                    | Rvalue::Take(_)
                    | Rvalue::BinaryOp { .. }
                    | Rvalue::UnaryOp { .. }
                    | Rvalue::Convert { .. }
                    | Rvalue::ConcatStrings(_)
                    | Rvalue::Uint8Array(_)
                    | Rvalue::Discriminant(_)
                    | Rvalue::TypeTag(_)
                    | Rvalue::Len(_)
                    | Rvalue::IsTypeTag { .. }
                    | Rvalue::CurrentPackage
                    | Rvalue::Heap { .. } => {}
                },
                StatementKind::VirtualFieldStore { iface, .. } => {
                    for_each_iface_template(iface, f);
                }
                StatementKind::Drop(_)
                | StatementKind::FreshCell { .. }
                | StatementKind::Intrinsic { .. }
                | StatementKind::StoreGlobal { .. }
                | StatementKind::Nop => {}
            }
        }
        if let Some(term) = &bb.terminator {
            match term {
                Terminator::NarrowBind { test, .. } => for_each_type_test_template(test, f),
                Terminator::VirtualCall { iface, .. } => for_each_iface_template(iface, f),
                Terminator::Goto { .. }
                | Terminator::Branch { .. }
                | Terminator::Switch { .. }
                | Terminator::Return
                | Terminator::Call { .. }
                | Terminator::CallValue { .. }
                | Terminator::Unreachable
                | Terminator::Spawn { .. }
                | Terminator::Await { .. }
                | Terminator::Throw { .. }
                | Terminator::Rethrow { .. }
                | Terminator::HeapCall { .. } => {}
            }
        }
    }
}

fn body_max_type_arg_slots(body: &MirFunctionBody, type_param_names: &[String]) -> usize {
    let mut max_slots = 0usize;
    for bb in &body.blocks {
        for stmt in &bb.statements {
            if let StatementKind::Intrinsic {
                op: baml_bcu::mir::IntrinsicOp::BindType { slot, .. },
                ..
            } = &stmt.kind
            {
                max_slots = max_slots.max((*slot as usize) + 1);
            }
        }
    }
    for_each_body_template(body, type_param_names, &mut |t| {
        max_slots = max_slots.max(max_type_arg_slot_below(t, usize::MAX));
    });
    max_slots
}

fn body_required_incoming_type_args(body: &MirFunctionBody, type_param_names: &[String]) -> usize {
    let mut min_bound_slot = usize::MAX;
    for bb in &body.blocks {
        for stmt in &bb.statements {
            if let StatementKind::Intrinsic {
                op: baml_bcu::mir::IntrinsicOp::BindType { slot, .. },
                ..
            } = &stmt.kind
            {
                min_bound_slot = min_bound_slot.min(*slot as usize);
            }
        }
    }
    let mut required = 0usize;
    for_each_body_template(body, type_param_names, &mut |t| {
        required = required.max(max_type_arg_slot_below(t, min_bound_slot));
    });
    required
}

fn body_required_type_args(
    body: &MirFunctionBody,
    type_param_names: &[String],
    sig_type_params: usize,
) -> u16 {
    if sig_type_params == 0 {
        return 0;
    }
    let mut required = 0usize;
    for_each_body_template(body, type_param_names, &mut |t| {
        required = required.max(max_type_arg_slot_below(t, sig_type_params));
    });
    u16::try_from(required).expect("body_required_type_args fits u16")
}

fn literal_to_type_key(lit: &Literal) -> TypeKey {
    match lit {
        Literal::Int(n) => TypeKey::LiteralInt(*n),
        Literal::Bool(b) => TypeKey::LiteralBool(*b),
        Literal::String(s) => TypeKey::LiteralString(s.clone()),
        Literal::Float(s) => {
            let f = s.parse::<f64>().unwrap_or(f64::NAN);
            TypeKey::LiteralFloat(f.to_bits())
        }
        Literal::Bigint(s) => TypeKey::LiteralBigint(s.to_string()),
    }
}

fn template_to_type_key_inner(ty: &TyTemplate) -> TypeKey {
    match ty {
        TyTemplate::Null => TypeKey::Null,
        TyTemplate::Bool => TypeKey::Bool,
        TyTemplate::Int => TypeKey::Int,
        TyTemplate::Float => TypeKey::Float,
        TyTemplate::String => TypeKey::String,
        TyTemplate::Uint8Array => TypeKey::Bytes,
        TyTemplate::Bigint => TypeKey::Bigint,
        TyTemplate::Class(id, args) => {
            TypeKey::Class(*id, args.iter().map(template_to_type_key_inner).collect())
        }
        TyTemplate::Enum(id) => TypeKey::Enum(*id),
        TyTemplate::EnumVariant(id, variant) => {
            TypeKey::EnumVariant(*id, variant.as_str().to_owned())
        }
        TyTemplate::Interface(id, args, assoc) => TypeKey::Interface(
            *id,
            args.iter().map(template_to_type_key_inner).collect(),
            assoc
                .iter()
                .map(|(n, t)| (n.as_str().to_owned(), template_to_type_key_inner(t)))
                .collect(),
        ),
        TyTemplate::List(inner) => TypeKey::Array(Box::new(template_to_type_key_inner(inner))),
        TyTemplate::Map { key, value } => TypeKey::Map(
            Box::new(template_to_type_key_inner(key)),
            Box::new(template_to_type_key_inner(value)),
        ),
        TyTemplate::Tuple(elems) => {
            TypeKey::Tuple(elems.iter().map(template_to_type_key_inner).collect())
        }
        TyTemplate::Union(members) => {
            normalize_union_keys(members.iter().map(template_to_type_key_inner).collect())
        }
        TyTemplate::Literal(lit, _) => literal_to_type_key(lit),
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => TypeKey::Function(
            params
                .iter()
                .map(|p| {
                    (
                        p.name.as_ref().map(|n| n.as_str().to_owned()),
                        template_to_type_key_inner(&p.ty),
                        p.mode,
                    )
                })
                .collect(),
            Box::new(template_to_type_key_inner(ret)),
            Box::new(template_to_type_key_inner(throws)),
        ),
        TyTemplate::Future(ok, err) => TypeKey::Future(
            Box::new(template_to_type_key_inner(ok)),
            Box::new(template_to_type_key_inner(err)),
        ),
        TyTemplate::Never => TypeKey::Never,
        TyTemplate::Type => TypeKey::Type,
        TyTemplate::TypeAlias(id) => TypeKey::TypeAlias(*id),
        TyTemplate::TypeArgRef(slot) => TypeKey::TypeArgRef(*slot),
        TyTemplate::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => TypeKey::AssociatedTypeProjection {
            base: Box::new(template_to_type_key_inner(base)),
            iface: interface.name,
            iface_args: interface
                .generics
                .iter()
                .map(template_to_type_key_inner)
                .collect(),
            iface_assoc: interface
                .associated_types
                .iter()
                .map(|(n, t)| (n.as_str().to_owned(), template_to_type_key_inner(t)))
                .collect(),
            member: member.as_str().to_owned(),
        },
        TyTemplate::Resource => TypeKey::Resource,
        TyTemplate::PromptAst => TypeKey::PromptAst,
        TyTemplate::Unknown => TypeKey::Unknown,
    }
}

pub(crate) fn interface_req_ty_to_type_key(
    iface_id: TypeDefId,
    iface: &baml_bcu::LocalInterfaceDecl,
    ty: &RuntimeTy,
) -> TypeKey {
    runtime_ty_to_type_key_scoped(ty, Some((iface_id, iface)))
}

fn runtime_ty_to_type_key_inner(ty: &RuntimeTy) -> TypeKey {
    runtime_ty_to_type_key_scoped(ty, None)
}

fn runtime_ty_to_type_key_scoped(
    ty: &RuntimeTy,
    iface_scope: Option<(TypeDefId, &baml_bcu::LocalInterfaceDecl)>,
) -> TypeKey {
    let rec = |t: &RuntimeTy| runtime_ty_to_type_key_scoped(t, iface_scope);
    match ty {
        RuntimeTy::Null => TypeKey::Null,
        RuntimeTy::Bool => TypeKey::Bool,
        RuntimeTy::Int => TypeKey::Int,
        RuntimeTy::Float => TypeKey::Float,
        RuntimeTy::String => TypeKey::String,
        RuntimeTy::Uint8Array => TypeKey::Bytes,
        RuntimeTy::Bigint => TypeKey::Bigint,
        RuntimeTy::Class(id, args) => TypeKey::Class(*id, args.iter().map(rec).collect()),
        RuntimeTy::Enum(id) => TypeKey::Enum(*id),
        RuntimeTy::EnumVariant(id, variant) => {
            TypeKey::EnumVariant(*id, variant.as_str().to_owned())
        }
        RuntimeTy::Interface(id, args, assoc) => TypeKey::Interface(
            *id,
            args.iter().map(rec).collect(),
            assoc
                .iter()
                .map(|(n, t)| (n.as_str().to_owned(), rec(t)))
                .collect(),
        ),
        RuntimeTy::List(inner) => TypeKey::Array(Box::new(rec(inner))),
        RuntimeTy::Map { key, value } => TypeKey::Map(Box::new(rec(key)), Box::new(rec(value))),
        RuntimeTy::Tuple(elems) => TypeKey::Tuple(elems.iter().map(rec).collect()),
        RuntimeTy::Union(members) => normalize_union_keys(members.iter().map(rec).collect()),
        RuntimeTy::Literal(lit, _) => literal_to_type_key(lit),
        RuntimeTy::Function {
            params,
            ret,
            throws,
        } => TypeKey::Function(
            params
                .iter()
                .map(|p| {
                    (
                        p.name.as_ref().map(|n| n.as_str().to_owned()),
                        rec(&p.ty),
                        p.mode,
                    )
                })
                .collect(),
            Box::new(rec(ret)),
            Box::new(rec(throws)),
        ),
        RuntimeTy::Future(ok, err) => TypeKey::Future(Box::new(rec(ok)), Box::new(rec(err))),
        RuntimeTy::Never => TypeKey::Never,
        RuntimeTy::Type => TypeKey::Type,
        RuntimeTy::TypeAlias(id) => TypeKey::TypeAlias(*id),
        RuntimeTy::Resource => TypeKey::Resource,
        RuntimeTy::PromptAst => TypeKey::PromptAst,
        RuntimeTy::TypeVar(param) => {
            let Some((_, iface)) = iface_scope else {
                return TypeKey::Unknown;
            };
            // Slots, in order: type arguments, associated types, `Self`.
            let slot = if param.as_str() == "Self" {
                Some(iface.args.len() + iface.assoc.len())
            } else {
                iface
                    .args
                    .iter()
                    .position(|(name, _)| name.as_str() == param.as_str())
            };
            slot.map_or(TypeKey::Unknown, |slot| {
                TypeKey::TypeArgRef(u32::try_from(slot).expect("iface slot fits u32"))
            })
        }
        RuntimeTy::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => {
            if let Some((iface_id, iface)) = iface_scope
                && matches!(base.as_ref(), RuntimeTy::TypeVar(p) if p.as_str() == "Self")
                && interface.name == iface_id
                && let Some(assoc_idx) = iface.assoc.iter().position(|(n, _)| n == member)
            {
                let slot = iface.args.len() + assoc_idx;
                return TypeKey::TypeArgRef(
                    u32::try_from(slot).expect("iface assoc slot fits u32"),
                );
            }
            TypeKey::AssociatedTypeProjection {
                base: Box::new(rec(base)),
                iface: interface.name,
                iface_args: interface.generics.iter().map(rec).collect(),
                iface_assoc: interface
                    .associated_types
                    .iter()
                    .map(|(n, t)| (n.as_str().to_owned(), rec(t)))
                    .collect(),
                member: member.as_str().to_owned(),
            }
        }
        RuntimeTy::Unknown => TypeKey::Unknown,
    }
}

fn realized_ty_to_type_key_inner(ty: &RealizedTy) -> TypeKey {
    match ty {
        RealizedTy::Null => TypeKey::Null,
        RealizedTy::Bool => TypeKey::Bool,
        RealizedTy::Int => TypeKey::Int,
        RealizedTy::Float => TypeKey::Float,
        RealizedTy::String => TypeKey::String,
        RealizedTy::Uint8Array => TypeKey::Bytes,
        RealizedTy::Bigint => TypeKey::Bigint,
        RealizedTy::Class(id, args) => TypeKey::Class(
            *id,
            args.iter().map(realized_ty_to_type_key_inner).collect(),
        ),
        RealizedTy::Enum(id) => TypeKey::Enum(*id),
        RealizedTy::EnumVariant(id, variant) => {
            TypeKey::EnumVariant(*id, variant.as_str().to_owned())
        }
        RealizedTy::Interface(id, args, assoc) => TypeKey::Interface(
            *id,
            args.iter().map(realized_ty_to_type_key_inner).collect(),
            assoc
                .iter()
                .map(|(n, t)| (n.as_str().to_owned(), realized_ty_to_type_key_inner(t)))
                .collect(),
        ),
        RealizedTy::List(inner) => TypeKey::Array(Box::new(realized_ty_to_type_key_inner(inner))),
        RealizedTy::Map { key, value } => TypeKey::Map(
            Box::new(realized_ty_to_type_key_inner(key)),
            Box::new(realized_ty_to_type_key_inner(value)),
        ),
        RealizedTy::Tuple(elems) => {
            TypeKey::Tuple(elems.iter().map(realized_ty_to_type_key_inner).collect())
        }
        RealizedTy::Union(members) => {
            normalize_union_keys(members.iter().map(realized_ty_to_type_key_inner).collect())
        }
        RealizedTy::Literal(lit, _) => literal_to_type_key(lit),
        RealizedTy::Function {
            params,
            ret,
            throws,
        } => TypeKey::Function(
            params
                .iter()
                .map(|p| {
                    (
                        p.name.as_ref().map(|n| n.as_str().to_owned()),
                        realized_ty_to_type_key_inner(&p.ty),
                        p.mode,
                    )
                })
                .collect(),
            Box::new(realized_ty_to_type_key_inner(ret)),
            Box::new(realized_ty_to_type_key_inner(throws)),
        ),
        RealizedTy::Future(ok, err) => TypeKey::Future(
            Box::new(realized_ty_to_type_key_inner(ok)),
            Box::new(realized_ty_to_type_key_inner(err)),
        ),
        RealizedTy::Never => TypeKey::Never,
        RealizedTy::Type => TypeKey::Type,
        RealizedTy::TypeAlias(id) => TypeKey::TypeAlias(*id),
        RealizedTy::Resource => TypeKey::Resource,
        RealizedTy::PromptAst => TypeKey::PromptAst,
        RealizedTy::Unknown => TypeKey::Unknown,
    }
}

/// Identifies whether `iface_id` is one of the structural hook interfaces
/// (`FromJson`, `ToJson`, `Equals`, `ToString`).
fn structural_interface_kind(
    program: &LinkedMirProgram,
    iface_id: TypeDefId,
) -> Option<StructuralInterface> {
    let (pkg_idx, td) = program.type_def(iface_id);
    if let LocalTypeDecl::Interface(decl) = &td.decl {
        if let Some((kind, _)) = &decl.structural_default {
            return Some(*kind);
        }
        if matches!(
            program.package(*pkg_idx).kind,
            PackageKind::Language(baml_base::LangPackage::Baml)
        ) {
            return match td.name.as_str() {
                "FromJson" => Some(StructuralInterface::FromJson),
                "ToJson" => Some(StructuralInterface::ToJson),
                "Equals" => Some(StructuralInterface::Equals),
                "ToString" => Some(StructuralInterface::ToString),
                _ => None,
            };
        }
    }
    None
}

fn discover_concurrency_types(program: &LinkedMirProgram) -> ConcurrencyTypes {
    let mut found = ConcurrencyTypes::default();
    for pkg in &program.packages {
        if !matches!(
            pkg.kind,
            PackageKind::Language(baml_base::LangPackage::Baml)
        ) {
            continue;
        }
        for raw in pkg.type_def_range.clone() {
            let tid = TypeDefId::new(raw);
            let (_, td) = program.type_def(tid);
            let ns: Vec<&str> = td.namespace.iter().map(baml_base::Name::as_str).collect();
            match (ns.as_slice(), td.name.as_str()) {
                (["spawn"], "Plan") => found.plan_class = Some(tid),
                (["future"], "State") => found.future_state_enum = Some(tid),
                (["spawn"], "CancelToken") => found.cancel_token_class = Some(tid),
                (["sync"], "Semaphore") => found.semaphore_class = Some(tid),
                (["sync"], "Permit") => found.permit_class = Some(tid),
                _ => {}
            }
        }
    }
    found
}

/// Reads BCU-identity well-known `baml.*` type IDs straight out of
/// `LinkedMirProgram::well_known_types` with zero hardcoded class/namespace strings.
fn discover_well_known(program: &LinkedMirProgram) -> WellKnownTypes {
    let mut found = WellKnownTypes::default();
    for &(wk, tid) in &program.well_known_types {
        match wk {
            WellKnownType::DivisionByZero => {
                found.classes[WellKnownClass::DivisionByZero.index()] = Some(tid);
            }
            WellKnownType::IndexOutOfBounds => {
                found.classes[WellKnownClass::IndexOutOfBounds.index()] = Some(tid);
            }
            WellKnownType::InvalidFieldAccess => {
                found.classes[WellKnownClass::InvalidFieldAccess.index()] = Some(tid);
            }
            WellKnownType::MapKeyNotFound => {
                found.classes[WellKnownClass::MapKeyNotFound.index()] = Some(tid);
            }
            WellKnownType::StackOverflow => {
                found.classes[WellKnownClass::StackOverflow.index()] = Some(tid);
            }
            WellKnownType::AssertionFailed => {
                found.classes[WellKnownClass::AssertionFailed.index()] = Some(tid);
            }
            WellKnownType::Unreachable => {
                found.classes[WellKnownClass::Unreachable.index()] = Some(tid);
            }
            WellKnownType::Cancelled => {
                found.classes[WellKnownClass::Cancelled.index()] = Some(tid);
            }
            WellKnownType::UserPanic => {
                found.classes[WellKnownClass::UserPanic.index()] = Some(tid);
            }
            WellKnownType::Exit => {
                found.classes[WellKnownClass::Exit.index()] = Some(tid);
            }
            WellKnownType::AllocFailure => {
                found.classes[WellKnownClass::AllocFailure.index()] = Some(tid);
            }
            WellKnownType::HostUnavailable => {
                found.classes[WellKnownClass::HostUnavailable.index()] = Some(tid);
            }
            WellKnownType::NegativeBitShift => {
                found.classes[WellKnownClass::NegativeBitShift.index()] = Some(tid);
            }
            WellKnownType::SdkPanic => {
                found.classes[WellKnownClass::SdkPanic.index()] = Some(tid);
            }
            WellKnownType::HostContractViolation => {
                found.classes[WellKnownClass::HostContractViolation.index()] = Some(tid);
            }
            WellKnownType::InvalidArgument => {
                found.classes[WellKnownClass::InvalidArgument.index()] = Some(tid);
            }
            WellKnownType::ErrorContext => {
                found.classes[WellKnownClass::ErrorContext.index()] = Some(tid);
            }
            WellKnownType::StackTrace => {
                found.classes[WellKnownClass::StackTrace.index()] = Some(tid);
            }
            WellKnownType::StackFrame => {
                found.classes[WellKnownClass::StackFrame.index()] = Some(tid);
            }
            WellKnownType::JsonParseError => {
                found.classes[WellKnownClass::JsonParseError.index()] = Some(tid);
            }
            WellKnownType::JsonDecodeError => {
                found.classes[WellKnownClass::JsonDecodeError.index()] = Some(tid);
            }
            WellKnownType::JsonSerializationError => {
                found.classes[WellKnownClass::JsonSerializationError.index()] = Some(tid);
            }
            WellKnownType::DefaultHasher => {
                found.classes[WellKnownClass::DefaultHasher.index()] = Some(tid);
            }
            WellKnownType::OrderingEnum => {
                found.ordering_enum = Some(tid);
            }
        }
    }
    found
}

fn discover_ops_types(program: &LinkedMirProgram, well_known: &WellKnownTypes) -> OpsTypes {
    let mut found = OpsTypes {
        ordering_enum: well_known.ordering_enum,
        default_hasher_class: well_known.classes[WellKnownClass::DefaultHasher.index()],
        ..OpsTypes::default()
    };
    for pkg in &program.packages {
        if !matches!(
            pkg.kind,
            PackageKind::Language(baml_base::LangPackage::Baml)
        ) {
            continue;
        }
        for raw in pkg.type_def_range.clone() {
            let tid = TypeDefId::new(raw);
            let (_, td) = program.type_def(tid);
            let ns: Vec<&str> = td.namespace.iter().map(baml_base::Name::as_str).collect();
            match (ns.as_slice(), td.name.as_str()) {
                (["ops"], "Compare") => found.compare_iface = Some(tid),
                (["ops"], "Equals") => found.equals_iface = Some(tid),
                (["hash"], "Hasher") => found.hasher_iface = Some(tid),
                (["ops"], "Add") => found.binary_op_ifaces[0] = Some(tid),
                (["ops"], "Subtract") => found.binary_op_ifaces[1] = Some(tid),
                (["ops"], "Multiply") => found.binary_op_ifaces[2] = Some(tid),
                (["ops"], "Divide") => found.binary_op_ifaces[3] = Some(tid),
                (["ops"], "Remainder") => found.binary_op_ifaces[4] = Some(tid),
                (["ops"], "BitAnd") => found.binary_op_ifaces[5] = Some(tid),
                (["ops"], "BitOr") => found.binary_op_ifaces[6] = Some(tid),
                (["ops"], "BitXor") => found.binary_op_ifaces[7] = Some(tid),
                (["ops"], "ShiftLeft") => found.binary_op_ifaces[8] = Some(tid),
                (["ops"], "ShiftRight") => found.binary_op_ifaces[9] = Some(tid),
                _ => {}
            }
        }
        if let Some(dh_tid) = found.default_hasher_class {
            for raw_fn in pkg.func_range.clone() {
                let fid = FuncId::new(raw_fn);
                let (_, lf) = program.func(fid);
                if let FuncKey::Method { class, name } = &lf.key
                    && *class == dh_tid
                {
                    match name.as_str() {
                        "new" => found.default_hasher_new = Some(fid),
                        "_write" => found.default_hasher_write = Some(fid),
                        "_finish" => found.default_hasher_finish = Some(fid),
                        _ => {}
                    }
                }
            }
        }
    }
    found
}

struct ReachState<'a> {
    program: &'a LinkedMirProgram,
    concurrency_types: ConcurrencyTypes,
    well_known: WellKnownTypes,
    ops_types: OpsTypes,
    needs_native_async: bool,
    seeded_panics_for_native: bool,
    seeded_reflect_types: bool,
    seeded_packages: FxHashSet<baml_mir_linker::PackageIdx>,
    needed_rust_crates: BTreeSet<String>,
    needed_rust_crate_targets: BTreeSet<crate::NeededRustCrate>,
    seeded_rust_crates: FxHashSet<(baml_mir_linker::PackageIdx, String)>,
    bep092_rust_fns: BTreeSet<FuncId>,
    seen_funcs: BTreeSet<CompiledFuncKey>,
    trampoline_keys: BTreeSet<CompiledFuncKey>,
    raw_func_values: BTreeSet<FuncId>,
    seen_types: BTreeSet<TypeDefId>,
    seen_globals: BTreeSet<GlobalId>,
    strings: BTreeSet<String>,
    raw_bytes: BTreeSet<Vec<u8>>,
    static_types: BTreeSet<TypeKey>,
    class_hooks: FxHashMap<TypeDefId, ClassHooks>,
    interface_rules: BTreeMap<TypeDefId, BTreeSet<usize>>,
    called_iface_methods: FxHashMap<TypeDefId, FxHashSet<String>>,

    func_queue: VecDeque<CompiledFuncKey>,
    type_queue: VecDeque<TypeDefId>,
    global_queue: VecDeque<GlobalId>,
}

impl<'a> ReachState<'a> {
    fn new(program: &'a LinkedMirProgram) -> Self {
        let concurrency_types = discover_concurrency_types(program);
        let well_known = discover_well_known(program);
        let ops_types = discover_ops_types(program, &well_known);
        Self {
            program,
            concurrency_types,
            well_known,
            ops_types,
            needs_native_async: false,
            seeded_panics_for_native: false,
            seeded_reflect_types: false,
            seeded_packages: FxHashSet::default(),
            needed_rust_crates: BTreeSet::new(),
            needed_rust_crate_targets: BTreeSet::new(),
            seeded_rust_crates: FxHashSet::default(),
            bep092_rust_fns: BTreeSet::new(),
            seen_funcs: BTreeSet::new(),
            trampoline_keys: BTreeSet::new(),
            raw_func_values: BTreeSet::new(),
            seen_types: BTreeSet::new(),
            seen_globals: BTreeSet::new(),
            strings: BTreeSet::new(),
            raw_bytes: BTreeSet::new(),
            static_types: BTreeSet::new(),
            class_hooks: FxHashMap::default(),
            interface_rules: BTreeMap::new(),
            called_iface_methods: FxHashMap::default(),
            func_queue: VecDeque::new(),
            type_queue: VecDeque::new(),
            global_queue: VecDeque::new(),
        }
    }

    fn enqueue_json_error_classes(&mut self) {
        for wk in [
            WellKnownClass::JsonParseError,
            WellKnownClass::JsonDecodeError,
            WellKnownClass::JsonSerializationError,
        ] {
            if let Some(tid) = self.well_known.classes[wk.index()] {
                self.enqueue_type(tid);
            }
        }
    }

    fn enqueue_func(&mut self, fid: FuncId) {
        let (pkg_idx, lf) = self.program.func(fid);
        match &lf.body.kind {
            MirFunctionKind::Bytecode(_) => {
                let key = CompiledFuncKey::TopLevel(fid);
                if self.seen_funcs.insert(key.clone()) {
                    self.func_queue.push_back(key);
                }
            }
            MirFunctionKind::Builtin {
                rust: Some(rust_meta),
                native_key__vm_only,
                ..
            } => {
                let dispatch = classify_bep092_dispatch(self.program, *pkg_idx, lf, rust_meta);
                let external_crate = match dispatch {
                    Bep092Dispatch::NotBep092 => {
                        let sym = unimplemented_builtin_symbol(native_key__vm_only.as_deref());
                        self.register_raw_bytes(sym.as_bytes());
                        return;
                    }
                    Bep092Dispatch::NativeIntrinsic => {
                        if let Some(sig) = &lf.body.signature {
                            for pty in &sig.param_types {
                                self.visit_ty_template(pty);
                            }
                            self.visit_ty_template(&sig.return_type);
                            self.visit_ty_template(&sig.throws_type);
                        }
                        self.seed_panics_for_native();
                        if matches!(
                            self.program.package(*pkg_idx).kind,
                            PackageKind::Language(baml_base::LangPackage::Reflect)
                        ) {
                            self.seed_reflect_types_for_pkg(*pkg_idx);
                        }
                        return;
                    }
                    Bep092Dispatch::RuntimeBuiltin => None,
                    Bep092Dispatch::ExternalCrate(name) => Some(name.to_owned()),
                };
                if self.bep092_rust_fns.insert(fid) {
                    if let Some(sig) = &lf.body.signature {
                        for pty in &sig.param_types {
                            self.visit_ty_template(pty);
                        }
                        self.visit_ty_template(&sig.return_type);
                        self.visit_ty_template(&sig.throws_type);
                    }
                    if let FuncKey::Method { class, .. } = &lf.key {
                        self.enqueue_type(*class);
                    }
                    if rust_meta.directives.has(RustDirective::Async) {
                        self.needs_native_async = true;
                    }
                    self.seed_panics_for_native();

                    if let Some(crate_name) = external_crate {
                        let pkg = self.program.package(*pkg_idx);
                        let is_stdlib = matches!(pkg.kind, PackageKind::Language(_));
                        let package_name = pkg.display_name.as_str().to_owned();
                        if is_stdlib {
                            self.needed_rust_crates.insert(crate_name.clone());
                        }
                        self.needed_rust_crate_targets
                            .insert(crate::NeededRustCrate {
                                is_stdlib,
                                package_name,
                                crate_name: crate_name.clone(),
                            });

                        // Linker completeness guard: whenever any `rust function` in
                        // crate `C` is reachable, mark all classes/enums referenced by
                        // every `rust function` and `rust class` in `(pkg, C)` reachable
                        // so `program.o` emits every `__baml_class_*` / `__baml_enum_*`
                        // symbol that `lib<C>.a` could reference.
                        if self
                            .seeded_rust_crates
                            .insert((*pkg_idx, crate_name.clone()))
                        {
                            self.seed_rust_crate_types(*pkg_idx, &crate_name);
                        }
                    } else if matches!(
                        self.program.package(*pkg_idx).kind,
                        PackageKind::Language(baml_base::LangPackage::Reflect)
                    ) {
                        self.seed_reflect_types_for_pkg(*pkg_idx);
                        if let FuncKey::Method { class, name } = &lf.key
                            && name.as_str() == "root"
                        {
                            let (_, td) = self.program.type_def(*class);
                            if td.namespace.is_empty() && td.name.as_str() == "Package" {
                                self.seed_package_exports(self.program.root_package);
                            }
                        }
                    }
                }
            }
            MirFunctionKind::Builtin {
                native_key__vm_only,
                ..
            } => {
                if is_reflect_call_any_func(self.program, *pkg_idx, lf) {
                    self.seed_panics_for_native();
                    self.seed_reflect_types_for_pkg(*pkg_idx);
                } else {
                    let sym = unimplemented_builtin_symbol(native_key__vm_only.as_deref());
                    self.register_raw_bytes(sym.as_bytes());
                }
            }
        }
    }

    fn seed_panics_for_native(&mut self) {
        if self.seeded_panics_for_native {
            return;
        }
        self.seeded_panics_for_native = true;
        for (raw_idx, (_, td)) in self.program.type_defs.iter().enumerate() {
            if let LocalTypeDecl::Class(cls) = &td.decl
                && cls.is_panic
            {
                self.enqueue_type(TypeDefId::new(
                    u32::try_from(raw_idx).expect("TypeDefId fits u32"),
                ));
            }
        }
    }

    fn seed_reflect_types_for_pkg(&mut self, reflect_pkg_idx: baml_mir_linker::PackageIdx) {
        if self.seeded_reflect_types {
            return;
        }
        self.seeded_reflect_types = true;
        let type_range = self.program.package(reflect_pkg_idx).type_def_range.clone();
        for raw in type_range {
            let tid = TypeDefId::new(raw);
            let (_, td) = self.program.type_def(tid);
            let ns: Vec<&str> = td.namespace.iter().map(baml_base::Name::as_str).collect();
            let keep = matches!(
                (ns.as_slice(), td.name.as_str()),
                (
                    [],
                    "Type"
                        | "Class"
                        | "Enum"
                        | "Union"
                        | "Literal"
                        | "Array"
                        | "Map"
                        | "Interface"
                        | "Primitive"
                        | "Function"
                        | "Tuple"
                        | "Meta"
                        | "Diagnostic"
                        | "AnyClass"
                        | "AnyFunction"
                        | "Package"
                        | "Arg"
                        | "Signature"
                        | "InvalidArgumentError"
                ) | (["class"], "Field")
                    | (["enum"], "Value")
                    | (["function"], "Parameter")
                    | (
                        ["errors"],
                        "InvalidArgument" | "CompilationError" | "NotFound" | "TypeMismatch"
                    )
            );
            if keep {
                self.enqueue_type(tid);
            }
        }
    }

    fn seed_package_exports(&mut self, pkg_idx: baml_mir_linker::PackageIdx) {
        if !self.seeded_packages.insert(pkg_idx) {
            return;
        }
        if let Some(reflect_pkg_idx) =
            self.program.packages.iter().enumerate().find_map(|(i, p)| {
                matches!(
                    p.kind,
                    PackageKind::Language(baml_base::LangPackage::Reflect)
                )
                .then_some(baml_mir_linker::PackageIdx::new(
                    u32::try_from(i).expect("pkg idx fits u32"),
                ))
            })
        {
            self.seed_reflect_types_for_pkg(reflect_pkg_idx);
        }
        let pkg = self.program.package(pkg_idx);
        let type_range = pkg.type_def_range.clone();
        let func_range = pkg.func_range.clone();
        let global_range = pkg.global_range.clone();

        for raw in type_range {
            self.enqueue_type(TypeDefId::new(raw));
        }
        for raw in func_range {
            let fid = FuncId::new(raw);
            let (_, lf) = self.program.func(fid);
            if matches!(lf.key, FuncKey::Free(_))
                && !matches!(lf.body.origin, baml_bcu::mir::FunctionOrigin::Internal)
            {
                self.enqueue_func(fid);
                self.mark_needs_trampoline_top(fid);
                self.raw_func_values.insert(fid);
            }
        }
        for raw in global_range {
            self.enqueue_global(GlobalId::new(raw));
        }
    }

    fn seed_rust_crate_types(&mut self, pkg_idx: baml_mir_linker::PackageIdx, crate_name: &str) {
        let pkg = self.program.package(pkg_idx);
        let is_stdlib = matches!(pkg.kind, PackageKind::Language(_));
        let type_range = pkg.type_def_range.clone();
        let func_range = pkg.func_range.clone();

        if !is_stdlib {
            // Non-stdlib package with a reachable user Rust crate: seed static
            // descriptors for all local `Class` and `Enum` definitions (and
            // direct non-stdlib dependency `Class`/`Enum` definitions) so user
            // Rust code can construct/inspect any local or dependency BAML type.
            for raw in type_range {
                let tid = TypeDefId::new(raw);
                let (_, td) = self.program.type_def(tid);
                if matches!(td.decl, LocalTypeDecl::Class(_) | LocalTypeDecl::Enum(_)) {
                    self.enqueue_type(tid);
                }
            }
            let dep_targets: Vec<baml_mir_linker::PackageIdx> =
                pkg.edges.iter().map(|e| e.target).collect();
            for dep_idx in dep_targets {
                let dep_pkg = self.program.package(dep_idx);
                if matches!(dep_pkg.kind, PackageKind::Ordinary) {
                    let dep_type_range = dep_pkg.type_def_range.clone();
                    for raw in dep_type_range {
                        let tid = TypeDefId::new(raw);
                        let (_, td) = self.program.type_def(tid);
                        if matches!(td.decl, LocalTypeDecl::Class(_) | LocalTypeDecl::Enum(_)) {
                            self.enqueue_type(tid);
                        }
                    }
                }
            }
        } else {
            for raw in type_range {
                let tid = TypeDefId::new(raw);
                let (_, td) = self.program.type_def(tid);
                if let LocalTypeDecl::Class(cls) = &td.decl
                    && let Some(rust_cls) = &cls.rust
                    && rust_cls.crate_name.as_deref().unwrap_or("default") == crate_name
                {
                    self.enqueue_type(tid);
                }
            }
        }

        for raw in func_range {
            let fid = FuncId::new(raw);
            let (_, lf) = self.program.func(fid);
            let MirFunctionKind::Builtin { rust: Some(rm), .. } = &lf.body.kind else {
                continue;
            };
            let fn_crate = effective_rust_crate(self.program, lf, rm).unwrap_or("default");
            if fn_crate != crate_name {
                continue;
            }
            if let Some(sig) = &lf.body.signature {
                for pty in &sig.param_types {
                    self.visit_ty_template(pty);
                }
                self.visit_ty_template(&sig.return_type);
                self.visit_ty_template(&sig.throws_type);
            }
            if let FuncKey::Method { class, .. } = &lf.key {
                self.enqueue_type(*class);
            }
        }

        if !is_stdlib {
            return;
        }

        // Seed additional `baml.*` types that a `std_*` crate constructs dynamically
        // inside `Any`/`unknown`/`json`/`TomlValue` values (not visible in MIR signatures).
        match crate_name {
            "std_toml" => {
                self.enqueue_baml_types_matching(|ns, name| {
                    ns == ["toml"]
                        || (ns == ["time"]
                            && matches!(
                                name,
                                "ZonedDateTime" | "PlainDateTime" | "PlainDate" | "PlainTime"
                            ))
                });
            }
            "std_csv" => {
                self.enqueue_baml_types_matching(|ns, name| {
                    ns == ["csv"]
                        || (ns == ["iter"] && name == "Done")
                        || (ns == ["time"]
                            && matches!(name, "Instant" | "PlainDate" | "PlainDateTime"))
                });
            }
            "std_http" => {
                self.enqueue_baml_types_matching(|ns, name| {
                    ns == ["http"] || (ns == ["time"] && name == "Duration")
                });
            }
            "std_process" => {
                self.enqueue_baml_types_matching(|ns, name| {
                    ns == ["sys"] || (ns == ["time"] && name == "Duration")
                });
            }
            "std_net" => {
                self.enqueue_baml_types_matching(|ns, name| {
                    ns == ["net"] || (ns == ["time"] && name == "Duration")
                });
            }
            "std_ws" => {
                self.enqueue_baml_types_matching(|ns, name| {
                    ns == ["ws"] || (ns == ["time"] && name == "Duration")
                });
            }
            "std_fs" => {
                self.enqueue_baml_types_matching(|ns, _| ns == ["fs"]);
            }
            "std_sap" => {
                self.enqueue_baml_types_matching(|ns, _| ns == ["sap"]);
            }
            "std_json" => {
                self.enqueue_json_error_classes();
            }
            _ => {}
        }
    }

    fn enqueue_baml_types_matching(&mut self, pred: impl Fn(&[&str], &str) -> bool) {
        let mut to_enqueue = Vec::new();
        for pkg in &self.program.packages {
            if !matches!(
                pkg.kind,
                PackageKind::Language(baml_base::LangPackage::Baml)
            ) {
                continue;
            }
            for raw in pkg.type_def_range.clone() {
                let tid = TypeDefId::new(raw);
                let (_, td) = self.program.type_def(tid);
                let ns: Vec<&str> = td.namespace.iter().map(baml_base::Name::as_str).collect();
                if pred(&ns, td.name.as_str()) {
                    to_enqueue.push(tid);
                }
            }
        }
        for tid in to_enqueue {
            self.enqueue_type(tid);
        }
    }

    fn visit_mir_signature(&mut self, func: &MirFunction) {
        if let Some(sig) = &func.signature {
            for pty in &sig.param_types {
                self.visit_ty_template(pty);
            }
            self.visit_ty_template(&sig.return_type);
            self.visit_ty_template(&sig.throws_type);
        }
    }

    fn enqueue_lambda(&mut self, root: FuncId, path: Vec<usize>) {
        let key = CompiledFuncKey::Lambda { root, path };
        if self.seen_funcs.insert(key.clone()) {
            self.func_queue.push_back(key.clone());
        }
        if self.trampoline_keys.insert(key.clone()) {
            let CompiledFuncKey::Lambda { root, path } = &key else {
                unreachable!();
            };
            let program = self.program;
            let mut f = &program.func(*root).1.body;
            for &idx in path {
                f = &f.lambdas[idx];
            }
            self.visit_mir_signature(f);
        }
    }

    fn mark_needs_trampoline_top(&mut self, fid: FuncId) {
        let program = self.program;
        let (_, lf) = program.func(fid);
        if matches!(lf.body.kind, MirFunctionKind::Bytecode(_))
            && self.trampoline_keys.insert(CompiledFuncKey::TopLevel(fid))
        {
            self.visit_mir_signature(&lf.body);
        }
    }

    fn enqueue_type(&mut self, tid: TypeDefId) {
        if self.seen_types.insert(tid) {
            self.type_queue.push_back(tid);
        }
    }

    fn enqueue_global(&mut self, gid: GlobalId) {
        if self.seen_globals.insert(gid) {
            self.global_queue.push_back(gid);
        }
    }

    fn register_string(&mut self, s: &str) {
        if !self.strings.contains(s) {
            self.strings.insert(s.to_string());
        }
    }

    fn register_raw_bytes(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() && !self.raw_bytes.contains(bytes) {
            self.raw_bytes.insert(bytes.to_vec());
        }
    }

    fn register_type_key(&mut self, key: &TypeKey) {
        if !self.static_types.insert(key.clone()) {
            return;
        }
        match key {
            TypeKey::Class(tid, args) => {
                self.enqueue_type(*tid);
                for a in args {
                    self.register_type_key(a);
                }
            }
            TypeKey::Interface(tid, args, assoc) => {
                self.enqueue_type(*tid);
                for a in args {
                    self.register_type_key(a);
                }
                for (_, t) in assoc {
                    self.register_type_key(t);
                }
            }
            TypeKey::Enum(tid) | TypeKey::EnumVariant(tid, _) | TypeKey::TypeAlias(tid) => {
                self.enqueue_type(*tid);
            }
            TypeKey::Array(inner) | TypeKey::Optional(inner) => {
                self.register_type_key(inner);
            }
            TypeKey::Map(k, v) | TypeKey::Future(k, v) => {
                self.register_type_key(k);
                self.register_type_key(v);
            }
            TypeKey::Tuple(elems) | TypeKey::Union(elems) => {
                for e in elems {
                    self.register_type_key(e);
                }
            }
            TypeKey::Function(params, ret, throws) => {
                for (_, pty, _) in params {
                    self.register_type_key(pty);
                }
                self.register_type_key(ret);
                self.register_type_key(throws);
            }
            TypeKey::AssociatedTypeProjection {
                base,
                iface,
                iface_args,
                iface_assoc,
                ..
            } => {
                self.register_type_key(base);
                self.enqueue_type(*iface);
                for a in iface_args {
                    self.register_type_key(a);
                }
                for (_, t) in iface_assoc {
                    self.register_type_key(t);
                }
            }
            TypeKey::Null
            | TypeKey::Bool
            | TypeKey::Int
            | TypeKey::Float
            | TypeKey::String
            | TypeKey::Bytes
            | TypeKey::Bigint
            | TypeKey::LiteralInt(_)
            | TypeKey::LiteralBool(_)
            | TypeKey::LiteralString(_)
            | TypeKey::LiteralFloat(_)
            | TypeKey::LiteralBigint(_)
            | TypeKey::Resource
            | TypeKey::PromptAst
            | TypeKey::Unknown
            | TypeKey::Never
            | TypeKey::Type
            | TypeKey::TypeArgRef(_) => {}
        }
    }

    fn visit_ty_template(&mut self, ty: &TyTemplate) {
        let key = template_to_type_key(self.program, ty);
        self.register_type_key(&key);
    }

    fn visit_runtime_ty(&mut self, ty: &RuntimeTy) {
        let key = runtime_ty_to_type_key(self.program, ty);
        self.register_type_key(&key);
    }

    fn visit_realized_ty(&mut self, ty: &RealizedTy) {
        let key = realized_ty_to_type_key(self.program, ty);
        self.register_type_key(&key);
    }

    fn run_worklist(&mut self) {
        loop {
            let mut progressed = false;

            while let Some(key) = self.func_queue.pop_front() {
                progressed = true;
                self.visit_compiled_func(&key);
            }

            while let Some(tid) = self.type_queue.pop_front() {
                progressed = true;
                self.visit_type_def(tid);
            }

            while let Some(gid) = self.global_queue.pop_front() {
                progressed = true;
                let (_, lg) = self.program.global(gid);
                self.visit_runtime_ty(&lg.ty);
            }

            if !progressed {
                break;
            }
        }
    }

    fn visit_type_def(&mut self, tid: TypeDefId) {
        let (_, td) = self.program.type_def(tid);
        match &td.decl {
            LocalTypeDecl::Class(cls) => {
                self.visit_class_decl(tid, cls);
                self.activate_impl_rules_for_nominal(tid);
            }
            LocalTypeDecl::Enum(_) => {
                self.register_type_key(&TypeKey::Enum(tid));
                self.attach_class_or_enum_hooks(tid, None);
                self.activate_impl_rules_for_nominal(tid);
            }
            LocalTypeDecl::Interface(iface) => {
                self.register_type_key(&TypeKey::Interface(tid, Vec::new(), Vec::new()));
                for f in &iface.fields {
                    self.visit_runtime_ty(&f.ty);
                }
                for req in &iface.requires {
                    self.enqueue_type(req.name);
                    for ty in req
                        .generics
                        .iter()
                        .chain(req.associated_types.iter().map(|(_, t)| t))
                    {
                        let k = interface_req_ty_to_type_key(tid, iface, ty);
                        self.register_type_key(&k);
                    }
                }
                // Only enqueue interface default methods that are actually invoked
                // via `VirtualCall` on this interface (avoiding dragging in all 30
                // unused `Iterator` adapter defaults for a plain `for..in` loop).
                let called: Vec<String> = self
                    .called_iface_methods
                    .get(&tid)
                    .map(|set| set.iter().cloned().collect())
                    .unwrap_or_default();
                for mname in &called {
                    self.enqueue_interface_default_method(tid, mname);
                }
                // Pull in `impl_rules` implementing this interface whose implementor
                // is either non-nominal (primitive/array/map/blanket) or already reachable.
                let matching: Vec<usize> = self
                    .program
                    .impl_rules
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, (_, rule))| {
                        if rule.interface != tid {
                            return None;
                        }
                        match &rule.for_ty_pattern {
                            TyTemplate::Class(cid, _) | TyTemplate::Enum(cid) => {
                                self.seen_types.contains(cid).then_some(idx)
                            }
                            _ => Some(idx),
                        }
                    })
                    .collect();
                for rule_idx in matching {
                    self.visit_impl_rule(tid, rule_idx);
                }
            }
            LocalTypeDecl::RecursiveTypeAlias { definition } => {
                self.register_type_key(&TypeKey::TypeAlias(tid));
                self.visit_realized_ty(definition);
            }
        }
    }

    fn record_virtual_call(&mut self, iface_id: TypeDefId, method: &str) {
        self.enqueue_type(iface_id);
        let inserted = self
            .called_iface_methods
            .entry(iface_id)
            .or_default()
            .insert(method.to_string());
        if inserted && self.seen_types.contains(&iface_id) {
            self.enqueue_interface_default_method(iface_id, method);
        }
    }

    fn enqueue_interface_default_method(&mut self, iface_id: TypeDefId, method: &str) {
        let (_, td) = self.program.type_def(iface_id);
        let LocalTypeDecl::Interface(iface) = &td.decl else {
            return;
        };
        if let Some(m) = iface.methods.iter().find(|m| m.name.as_str() == method) {
            let def_fn = m.default.or_else(|| {
                iface.structural_default.as_ref().and_then(|(_, methods)| {
                    methods
                        .iter()
                        .find(|(n, _)| n == &m.name)
                        .map(|(_, fid)| *fid)
                })
            });
            if let Some(fid) = def_fn {
                self.enqueue_func(fid);
                self.mark_needs_trampoline_top(fid);
            }
        }
    }

    fn activate_impl_rules_for_nominal(&mut self, nominal_tid: TypeDefId) {
        let matching: Vec<(TypeDefId, usize)> = self
            .program
            .impl_rules
            .iter()
            .enumerate()
            .filter_map(|(idx, (_, rule))| {
                let targets_nominal = matches!(
                    &rule.for_ty_pattern,
                    TyTemplate::Class(cid, _) | TyTemplate::Enum(cid) if *cid == nominal_tid
                );
                if targets_nominal && self.seen_types.contains(&rule.interface) {
                    Some((rule.interface, idx))
                } else {
                    None
                }
            })
            .collect();
        for (iface_id, rule_idx) in matching {
            self.visit_impl_rule(iface_id, rule_idx);
        }
    }

    fn visit_class_decl(&mut self, tid: TypeDefId, cls: &LocalClassDecl) {
        self.register_type_key(&TypeKey::Class(tid, Vec::new()));
        for field in &cls.fields {
            self.visit_runtime_ty(&field.ty);
            self.visit_ty_template(&field.template);
        }
        self.attach_class_or_enum_hooks(tid, cls.cleanup);
    }

    fn attach_class_or_enum_hooks(&mut self, tid: TypeDefId, cleanup: Option<FuncId>) {
        let mut hooks = self.class_hooks.remove(&tid).unwrap_or_default();
        if let Some(cf) = cleanup {
            hooks.cleanup = Some(cf);
            self.enqueue_func(cf);
        }

        // Scan `program.impl_rules` for structural hooks targeting `tid` (`FromJson`, `ToJson`, `Equals`, `ToString`).
        let mut discovered: Vec<(StructuralInterface, &str, FuncId)> = Vec::new();
        for (_, rule) in &self.program.impl_rules {
            let matches_tid = matches!(
                &rule.for_ty_pattern,
                TyTemplate::Class(c, _) | TyTemplate::Enum(c) if *c == tid
            );
            if !matches_tid {
                continue;
            }
            let Some(kind) = structural_interface_kind(self.program, rule.interface) else {
                continue;
            };
            for &(method_name, _) in kind.native_methods() {
                if let Some(&(_, fid)) =
                    rule.methods.iter().find(|(n, _)| n.as_str() == method_name)
                {
                    discovered.push((kind, method_name, fid));
                }
            }
        }

        for (kind, method_name, fid) in discovered {
            match (kind, method_name) {
                (StructuralInterface::FromJson, _) => {
                    // Never register compiler-synthesized structural default
                    // `FromJson` impls in `CLASS_HOOK_FROM_JSON`: `json.rs`'s
                    // `decode_class` already decodes fields structurally with
                    // full `child_type_args` (`NB-46`).
                    if !self.program.func(fid).1.body.origin.is_auto_derived() {
                        hooks.from_json = Some(fid);
                        self.enqueue_func(fid);
                    }
                }
                (StructuralInterface::ToJson, _) => {
                    hooks.to_json = Some(fid);
                    self.enqueue_func(fid);
                }
                (StructuralInterface::Equals, "eq") => {
                    hooks.eq = Some(fid);
                    self.enqueue_func(fid);
                }
                (StructuralInterface::Equals, "hash") => {
                    hooks.hash = Some(fid);
                    self.enqueue_func(fid);
                    if let Some(htid) = self.ops_types.default_hasher_class {
                        self.enqueue_type(htid);
                    }
                    if let Some(nfid) = self.ops_types.default_hasher_new {
                        self.enqueue_func(nfid);
                    }
                    if let Some(ffid) = self.ops_types.default_hasher_finish {
                        self.enqueue_func(ffid);
                    }
                    if let Some(itid) = self.ops_types.hasher_iface {
                        self.record_virtual_call(itid, "write");
                        self.record_virtual_call(itid, "finish");
                    }
                }
                (StructuralInterface::ToString, _) => {
                    hooks.to_string = Some(fid);
                    self.enqueue_func(fid);
                }
                (StructuralInterface::Compare | StructuralInterface::Equals, _) => {}
            }
        }

        if hooks.from_json.is_some()
            || hooks.to_json.is_some()
            || hooks.eq.is_some()
            || hooks.hash.is_some()
            || hooks.to_string.is_some()
            || hooks.cleanup.is_some()
        {
            self.class_hooks.insert(tid, hooks);
        }
    }

    fn visit_impl_rule(&mut self, iface_id: TypeDefId, rule_idx: usize) {
        if !self
            .interface_rules
            .entry(iface_id)
            .or_default()
            .insert(rule_idx)
        {
            return;
        }
        let rule = &self.program.impl_rules[rule_idx].1;
        // Register the rule's target type and interface type arguments (so
        // `ImplRuleObject::interface_args` preserves concrete types for double dispatch).
        self.visit_ty_template(&rule.for_ty_pattern);
        for arg in &rule.interface_args {
            self.visit_ty_template(arg);
        }
        for (_, assoc_ty) in &rule.interface_assoc {
            self.visit_ty_template(assoc_ty);
        }
        for param_bounds in &rule.generic_param_bounds {
            for bound in param_bounds {
                self.enqueue_type(bound.interface);
                for arg in &bound.args {
                    self.visit_ty_template(arg);
                }
                for (_, assoc_ty) in &bound.assoc {
                    self.visit_ty_template(assoc_ty);
                }
            }
        }
        for slot in 0..rule.generic_arity {
            self.register_type_key(&TypeKey::TypeArgRef(
                u32::try_from(slot).expect("rule generic_arity fits u32"),
            ));
        }
        for &(_, mfid) in &rule.methods {
            self.enqueue_func(mfid);
            self.mark_needs_trampoline_top(mfid);
        }
    }

    fn visit_compiled_func(&mut self, key: &CompiledFuncKey) {
        let (root_fid, base_path): (FuncId, Vec<usize>) = match key {
            CompiledFuncKey::TopLevel(fid) => (*fid, Vec::new()),
            CompiledFuncKey::Lambda { root, path } => (*root, path.clone()),
        };

        let func = {
            let mut f = &self.program.func(root_fid).1.body;
            for &idx in &base_path {
                f = &f.lambdas[idx];
            }
            f
        };

        let MirFunctionKind::Bytecode(body) = &func.kind else {
            return;
        };

        let type_param_names = func
            .signature
            .as_ref()
            .map_or(&[][..], |s| s.type_param_names.as_slice());

        for block in &body.blocks {
            for stmt in &block.statements {
                match &stmt.kind {
                    StatementKind::Assign { destination, value } => {
                        if matches!(
                            value,
                            Rvalue::Aggregate {
                                kind: AggregateKind::Array,
                                ..
                            } | Rvalue::Heap {
                                op: InlineHeapOp::Alloc(AllocHeapOp::ArrayFilled),
                                ..
                            }
                        ) && let Some(elem) =
                            dest_list_elem_template(body, destination, type_param_names)
                        {
                            self.visit_ty_template(&elem);
                        }
                        self.visit_rvalue(root_fid, &base_path, value);
                    }
                    StatementKind::VirtualFieldStore {
                        iface,
                        receiver,
                        value,
                        ..
                    } => {
                        self.enqueue_type(iface.name);
                        self.visit_operand(receiver);
                        self.visit_operand(value);
                    }
                    StatementKind::StoreGlobal { global, value } => {
                        self.enqueue_global(*global);
                        self.visit_operand(value);
                    }
                    StatementKind::Intrinsic { args, .. } => {
                        for a in args {
                            self.visit_operand(a);
                        }
                    }
                    StatementKind::Drop(_)
                    | StatementKind::FreshCell { .. }
                    | StatementKind::Nop => {}
                }
            }

            if let Some(term) = &block.terminator {
                self.visit_terminator(term);
            }
        }
    }

    fn visit_rvalue(&mut self, root_fid: FuncId, base_path: &[usize], rvalue: &Rvalue) {
        match rvalue {
            Rvalue::Use(op) | Rvalue::Narrow(op) | Rvalue::Widen(op) => {
                self.visit_operand(op);
            }
            Rvalue::BinaryOp { left, right, .. } => {
                self.visit_operand(left);
                self.visit_operand(right);
            }
            Rvalue::UnaryOp { operand, .. }
            | Rvalue::Convert { operand, .. }
            | Rvalue::IsTypeTag { operand, .. } => {
                self.visit_operand(operand);
            }
            Rvalue::ConcatStrings(ops) => {
                for op in ops {
                    self.visit_operand(op);
                }
            }
            Rvalue::Array(elem_ty, elems) => {
                self.visit_ty_template(elem_ty);
                for op in elems {
                    self.visit_operand(op);
                }
            }
            Rvalue::Map(key_ty, val_ty, entries) => {
                self.visit_ty_template(key_ty);
                self.visit_ty_template(val_ty);
                for (k, v) in entries {
                    self.visit_operand(k);
                    self.visit_operand(v);
                }
            }
            Rvalue::Aggregate { kind, fields } => {
                match kind {
                    AggregateKind::Class {
                        class,
                        type_arg_templates,
                        ..
                    } => {
                        self.enqueue_type(*class);
                        for t in type_arg_templates {
                            self.visit_ty_template(t);
                        }
                        if self.concurrency_types.plan_class == Some(*class)
                            && type_arg_templates.len() >= 2
                        {
                            let fut_tmpl = TyTemplate::Future(
                                Box::new(type_arg_templates[0].clone()),
                                Box::new(type_arg_templates[1].clone()),
                            );
                            self.visit_ty_template(&fut_tmpl);
                        }
                    }
                    AggregateKind::Tuple { element_templates } => {
                        for t in element_templates {
                            self.visit_ty_template(t);
                        }
                    }
                    AggregateKind::Array => {}
                }
                for f in fields {
                    self.visit_operand(f);
                }
            }
            Rvalue::IsType { operand, test } => {
                self.visit_operand(operand);
                self.visit_type_test(test);
            }
            Rvalue::SatisfiesBound { ty, bound } => {
                self.visit_operand(ty);
                self.enqueue_type(bound.name);
                let bound_tmpl = TyTemplate::Interface(
                    bound.name,
                    bound.generics.clone(),
                    bound.associated_types.clone(),
                );
                self.visit_ty_template(&bound_tmpl);
            }
            Rvalue::MakeClosure {
                lambda_idx,
                captures,
                type_arg_templates,
            } => {
                let mut child_path = base_path.to_vec();
                child_path.push(*lambda_idx);
                self.enqueue_lambda(root_fid, child_path);
                for c in captures {
                    self.visit_operand(c);
                }
                for t in type_arg_templates {
                    self.visit_ty_template(t);
                }
            }
            Rvalue::MakeBoundMethod {
                func,
                receiver,
                frame,
            } => {
                self.enqueue_func(*func);
                self.mark_needs_trampoline_top(*func);
                self.raw_func_values.insert(*func);
                self.visit_operand(receiver);
                if let baml_bcu::mir::BoundFrame::Explicit(ts) = frame {
                    for t in ts {
                        self.visit_ty_template(t);
                    }
                }
            }
            Rvalue::MakeVirtualBoundMethod {
                iface,
                method,
                receiver,
                type_args,
            } => {
                self.enqueue_type(iface.name);
                if self
                    .called_iface_methods
                    .entry(iface.name)
                    .or_default()
                    .insert(method.clone())
                {
                    self.enqueue_interface_default_method(iface.name, method);
                }
                for g in &iface.generics {
                    self.visit_ty_template(g);
                }
                for t in type_args {
                    self.visit_ty_template(t);
                }
                self.visit_operand(receiver);
            }
            Rvalue::MakeVirtualFunction {
                self_ty,
                iface,
                method,
                type_args,
            } => {
                self.visit_ty_template(self_ty);
                self.enqueue_type(iface.name);
                if self
                    .called_iface_methods
                    .entry(iface.name)
                    .or_default()
                    .insert(method.clone())
                {
                    self.enqueue_interface_default_method(iface.name, method);
                }
                for g in &iface.generics {
                    self.visit_ty_template(g);
                }
                for a in type_args {
                    self.visit_operand(a);
                }
            }
            Rvalue::VirtualFieldAccess {
                iface, receiver, ..
            } => {
                self.enqueue_type(iface.name);
                self.visit_operand(receiver);
            }
            Rvalue::MakeGenericFunction {
                func,
                type_arg_templates,
            } => {
                self.enqueue_func(*func);
                self.mark_needs_trampoline_top(*func);
                self.raw_func_values.insert(*func);
                for t in type_arg_templates {
                    self.visit_ty_template(t);
                }
            }
            Rvalue::MakeGenericFunctionFromValue {
                value,
                type_arg_templates,
            } => {
                self.visit_operand(value);
                for t in type_arg_templates {
                    self.visit_ty_template(t);
                }
            }
            Rvalue::LoadType { template: tmpl, .. } => {
                self.visit_ty_template(tmpl);
            }
            Rvalue::Uint8Array(bytes) => {
                self.register_raw_bytes(bytes);
            }
            Rvalue::CurrentPackage => {
                let (pkg_idx, _) = self.program.func(root_fid);
                self.seed_package_exports(*pkg_idx);
            }
            Rvalue::TraceHookSettings { .. }
            | Rvalue::IsOmitted(_)
            | Rvalue::Take(_)
            | Rvalue::Discriminant(_)
            | Rvalue::TypeTag(_)
            | Rvalue::Len(_) => {}
            Rvalue::Heap { op, args } => {
                self.visit_inline_heap_op(*op);
                for a in args {
                    self.visit_operand(a);
                }
            }
        }
    }

    fn visit_inline_heap_op(&mut self, op: InlineHeapOp) {
        match op {
            InlineHeapOp::Pure(sub) => match sub {
                PureHeapOp::FutureState => {
                    if let Some(tid) = self.concurrency_types.future_state_enum {
                        self.enqueue_type(tid);
                    }
                }
                PureHeapOp::StringLen
                | PureHeapOp::StringByteLen
                | PureHeapOp::ArrayIsPrimitive
                | PureHeapOp::ArrayAt
                | PureHeapOp::FutureId
                | PureHeapOp::CancelTokenIsCancelled
                | PureHeapOp::SemaphoreCapacity
                | PureHeapOp::SemaphoreActiveCount
                | PureHeapOp::SemaphoreQueuedCount
                | PureHeapOp::SyncAdmitted => {}
            },
            InlineHeapOp::Alloc(sub) => match sub {
                AllocHeapOp::CancelTokenNew | AllocHeapOp::CancelTokenAny => {
                    if let Some(tid) = self.concurrency_types.cancel_token_class {
                        self.enqueue_type(tid);
                    }
                }
                AllocHeapOp::StringChars
                | AllocHeapOp::StringSlice
                | AllocHeapOp::StringToUtf8
                | AllocHeapOp::ArrayConcat
                | AllocHeapOp::ArrayReverse
                | AllocHeapOp::ArraySlice
                | AllocHeapOp::ArrayFilled
                | AllocHeapOp::MapEntries
                | AllocHeapOp::MapEntryAt
                | AllocHeapOp::BytesConcat
                | AllocHeapOp::BytesSlice
                | AllocHeapOp::BytesToString
                | AllocHeapOp::SyncHeld
                | AllocHeapOp::DeepCopy => {}
            },
            InlineHeapOp::InPlaceMut(sub) => match sub {
                InPlaceMutHeapOp::PreserveErrorContext
                | InPlaceMutHeapOp::ArrayPop
                | InPlaceMutHeapOp::ArrayClear
                | InPlaceMutHeapOp::ArrayRemoveAt
                | InPlaceMutHeapOp::MapClear
                | InPlaceMutHeapOp::BytesSort
                | InPlaceMutHeapOp::FutureCancel
                | InPlaceMutHeapOp::CancelTokenCancel
                | InPlaceMutHeapOp::PermitRelease
                | InPlaceMutHeapOp::SyncExit
                | InPlaceMutHeapOp::CleanupBegin => {}
            },
            InlineHeapOp::InPlaceMutAlloc(sub) => match sub {
                InPlaceMutAllocHeapOp::SemaphoreAdmit => {
                    if let Some(tid) = self.concurrency_types.permit_class {
                        self.enqueue_type(tid);
                    }
                }
                InPlaceMutAllocHeapOp::ArrayPush | InPlaceMutAllocHeapOp::SyncEnter => {}
            },
        }
    }

    fn visit_call_heap_op(&mut self, op: CallHeapOp) {
        match op {
            CallHeapOp::Fallible(sub) => match sub {
                FallibleHeapOp::SemaphoreNew => {
                    if let Some(tid) = self.concurrency_types.semaphore_class {
                        self.enqueue_type(tid);
                    }
                }
                FallibleHeapOp::JsonDecode
                | FallibleHeapOp::JsonStringify
                | FallibleHeapOp::JsonFrom
                | FallibleHeapOp::JsonTo
                | FallibleHeapOp::ToJsonDefault
                | FallibleHeapOp::FromJsonStructuralDefault => {
                    self.enqueue_json_error_classes();
                }
                FallibleHeapOp::CompareStructuralDefault => {
                    if let Some(tid) = self.ops_types.ordering_enum {
                        self.enqueue_type(tid);
                    }
                    if let Some(tid) = self.ops_types.compare_iface {
                        self.record_virtual_call(tid, "cmp");
                    }
                }
                FallibleHeapOp::HashStructuralDefault => {
                    if let Some(tid) = self.ops_types.hasher_iface {
                        self.record_virtual_call(tid, "write");
                        self.record_virtual_call(tid, "finish");
                    }
                    if let Some(tid) = self.ops_types.equals_iface {
                        self.record_virtual_call(tid, "hash");
                    }
                    if let Some(tid) = self.ops_types.default_hasher_class {
                        self.enqueue_type(tid);
                    }
                    if let Some(fid) = self.ops_types.default_hasher_new {
                        self.enqueue_func(fid);
                    }
                    if let Some(fid) = self.ops_types.default_hasher_write {
                        self.enqueue_func(fid);
                    }
                    if let Some(fid) = self.ops_types.default_hasher_finish {
                        self.enqueue_func(fid);
                    }
                }
                FallibleHeapOp::DispatchBinaryOp => {
                    for (idx, tid_opt) in self.ops_types.binary_op_ifaces.into_iter().enumerate() {
                        if let Some(tid) = tid_opt {
                            self.record_virtual_call(tid, BINARY_OP_METHOD_NAMES[idx]);
                        }
                    }
                }
                FallibleHeapOp::ArrayPrimitiveSort
                | FallibleHeapOp::StringFromUtf8
                | FallibleHeapOp::ArrayInsert
                | FallibleHeapOp::ArraySplice
                | FallibleHeapOp::ArrayJoin
                | FallibleHeapOp::MapHas
                | FallibleHeapOp::MapGet
                | FallibleHeapOp::MapIndex
                | FallibleHeapOp::MapSet
                | FallibleHeapOp::MapDelete
                | FallibleHeapOp::MapGetOrInsert
                | FallibleHeapOp::BytesZeroes
                | FallibleHeapOp::ToStringDefault
                | FallibleHeapOp::ToStringPrimitive
                | FallibleHeapOp::EqualsStructuralDefault
                | FallibleHeapOp::StackTraceToString
                | FallibleHeapOp::ErrorContextToString
                | FallibleHeapOp::EqualsEquals => {}
            },
            CallHeapOp::Suspend(sub) => match sub {
                SuspendHeapOp::CallHostValue => {
                    self.register_raw_bytes(sub.name().as_bytes());
                }
                SuspendHeapOp::SysSleep
                | SuspendHeapOp::SyncWait
                | SuspendHeapOp::SyncWaitPermit
                | SuspendHeapOp::AwaitAny
                | SuspendHeapOp::TaskReport
                | SuspendHeapOp::TaskStack
                | SuspendHeapOp::SysCollectGarbage => {}
            },
        }
    }

    fn visit_type_test(&mut self, test: &TypeTest) {
        match test {
            TypeTest::Class { class, args } => {
                self.enqueue_type(*class);
                for a in args {
                    self.visit_ty_template(a);
                }
                let key = TypeKey::Class(
                    *class,
                    args.iter()
                        .map(|a| template_to_type_key(self.program, a))
                        .collect(),
                );
                self.register_type_key(&key);
            }
            TypeTest::Enum(id) => {
                self.enqueue_type(*id);
                self.register_type_key(&TypeKey::Enum(*id));
            }
            TypeTest::Template(tmpl) => {
                self.visit_ty_template(tmpl);
            }
        }
    }

    fn visit_terminator(&mut self, term: &Terminator) {
        match term {
            Terminator::Branch { condition, .. } => self.visit_operand(condition),
            Terminator::NarrowBind { source, test, .. } => {
                self.visit_operand(source);
                self.visit_type_test(test);
            }
            Terminator::Switch {
                discriminant, arms, ..
            } => {
                self.visit_operand(discriminant);
                for &(key, _) in arms {
                    if let SwitchKey::Class(tid) = key {
                        self.enqueue_type(tid);
                    }
                }
            }
            Terminator::Call { callee, args, .. } => {
                // Direct call: enqueue the callee without requiring a RawFunctionObject unless used as a value.
                match callee {
                    Operand::Constant(
                        Constant::Function(fid)
                        | Constant::GenericFunction { func: fid, .. }
                        | Constant::GlobalInitializer(fid),
                    ) => {
                        self.enqueue_func(*fid);
                        if let Operand::Constant(Constant::GenericFunction { type_args, .. }) =
                            callee
                        {
                            for ta in type_args {
                                self.visit_realized_ty(ta);
                            }
                        }
                    }
                    other => self.visit_operand(other),
                }
                for a in args {
                    self.visit_operand(a);
                }
            }
            Terminator::CallValue {
                layout,
                callee,
                args,
                ..
            } => {
                if layout.0.iter().any(Option::is_some) {
                    let encoded = encode_call_layout(layout);
                    self.register_raw_bytes(&encoded);
                }
                self.visit_operand(callee);
                for a in args {
                    self.visit_operand(a);
                }
            }
            Terminator::VirtualCall {
                iface,
                method,
                args,
                ..
            } => {
                self.record_virtual_call(iface.name, method);
                for g in &iface.generics {
                    self.visit_ty_template(g);
                }
                for a in args {
                    self.visit_operand(a);
                }
            }
            Terminator::Throw { value } => self.visit_operand(value),
            Terminator::Rethrow { value, context } => {
                self.visit_operand(value);
                self.visit_operand(context);
            }
            Terminator::Spawn { plan, .. } => {
                if let Some(tid) = self.concurrency_types.plan_class {
                    self.enqueue_type(tid);
                }
                self.visit_operand(plan);
            }
            Terminator::Await { .. } => {}
            Terminator::HeapCall {
                op,
                type_args,
                args,
                ..
            } => {
                self.visit_call_heap_op(*op);
                for ta in type_args {
                    self.visit_operand(ta);
                }
                for a in args {
                    self.visit_operand(a);
                }
            }
            Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {}
        }
    }

    fn visit_operand(&mut self, op: &Operand) {
        if let Operand::Constant(c) = op {
            match c {
                Constant::String(s) => self.register_string(s),
                Constant::EnumVariant { enum_ref, .. } => {
                    self.enqueue_type(*enum_ref);
                }
                Constant::Function(fid) => {
                    self.enqueue_func(*fid);
                    self.mark_needs_trampoline_top(*fid);
                    self.raw_func_values.insert(*fid);
                }
                Constant::GenericFunction { func, type_args } => {
                    self.enqueue_func(*func);
                    self.mark_needs_trampoline_top(*func);
                    self.raw_func_values.insert(*func);
                    for ta in type_args {
                        self.visit_realized_ty(ta);
                    }
                }
                Constant::GlobalItem(gid) => {
                    self.enqueue_global(*gid);
                }
                Constant::GlobalInitializer(fid) => {
                    self.enqueue_func(*fid);
                }
                Constant::Bigint(bi) => {
                    if i64::try_from(bi).is_err() {
                        let le_bytes = bi.to_signed_bytes_le();
                        self.register_raw_bytes(&le_bytes);
                    }
                }
                Constant::Int(_)
                | Constant::Float(_)
                | Constant::Bool(_)
                | Constant::Null
                | Constant::OmittedArg => {}
            }
        }
    }

    fn finish(self, init_funcs: Vec<FuncId>) -> ReachableSet {
        let mut funcs = Vec::with_capacity(self.seen_funcs.len());
        let mut func_id_map = FxHashMap::default();
        let mut top_level_funcs = FxHashMap::default();

        // Collect all top-level class hook FuncIds so their parameters stay Boxed
        // (protects against mismatched dynamic hook inputs, e.g. FromJson).
        let mut class_hook_fids = FxHashSet::default();
        for hooks in self.class_hooks.values() {
            for fid in [
                hooks.from_json,
                hooks.to_json,
                hooks.eq,
                hooks.hash,
                hooks.to_string,
                hooks.cleanup,
            ]
            .into_iter()
            .flatten()
            {
                class_hook_fids.insert(fid);
            }
        }

        for (idx, key) in self.seen_funcs.into_iter().enumerate() {
            let id = CompiledFuncId(u32::try_from(idx).expect("compiled func count fits u32"));
            let (is_closure, is_class_hook, mir_func, symbol_name, display_name) = match &key {
                CompiledFuncKey::TopLevel(fid) => {
                    let (pkg_idx, lf) = self.program.func(*fid);
                    let dname = format_func_display_name(self.program, *pkg_idx, &lf.key);
                    let sym = format!("__baml_fn_{}", fid.raw());
                    top_level_funcs.insert(*fid, id);
                    (false, class_hook_fids.contains(fid), &lf.body, sym, dname)
                }
                CompiledFuncKey::Lambda { root, path } => {
                    let (pkg_idx, lf) = self.program.func(*root);
                    let mut f = &lf.body;
                    for &p in path {
                        f = &f.lambdas[p];
                    }
                    let mut path_suffix = String::new();
                    for p in path {
                        use std::fmt::Write as _;
                        let _ = write!(path_suffix, "_{p}");
                    }
                    let sym = format!("__baml_fn_{}_lam{path_suffix}", root.raw());
                    let dname = format!(
                        "{}#lambda{path_suffix}",
                        format_func_display_name(self.program, *pkg_idx, &lf.key)
                    );
                    (true, false, f, sym, dname)
                }
            };

            let type_param_names = mir_func
                .signature
                .as_ref()
                .map_or(&[][..], |s| s.type_param_names.as_slice());
            let sig_type_params = type_param_names.len();
            let (
                block_count,
                stmt_count,
                body_type_slots,
                required_incoming_type_args,
                body_req_type_args,
                param_abis,
                ret_abi,
            ) = match &mir_func.kind {
                MirFunctionKind::Bytecode(body) => {
                    let (param_abis, ret_abi) =
                        compute_initial_call_abi(mir_func, body, is_class_hook);
                    (
                        body.blocks.len(),
                        body.blocks.iter().map(|b| b.statements.len()).sum(),
                        body_max_type_arg_slots(body, type_param_names),
                        body_required_incoming_type_args(body, type_param_names),
                        body_required_type_args(body, type_param_names, sig_type_params),
                        param_abis,
                        ret_abi,
                    )
                }
                MirFunctionKind::Builtin { .. } => (
                    0,
                    0,
                    0,
                    sig_type_params,
                    u16::try_from(sig_type_params).expect("sig_type_params fits u16"),
                    vec![CallValAbi::Boxed; mir_func.arity],
                    CallValAbi::Boxed,
                ),
            };
            let type_arity = sig_type_params.max(body_type_slots);

            func_id_map.insert(key.clone(), id);
            funcs.push(CompiledFuncSpec {
                id,
                key,
                symbol_name,
                display_name,
                is_closure,
                type_arity,
                required_incoming_type_args,
                body_required_type_args: body_req_type_args,
                arity: mir_func.arity,
                param_abis,
                ret_abi,
                can_throw: false,
                block_count,
                stmt_count,
            });
        }

        // Belt-and-suspenders pass: if any direct call site omits a parameter or
        // explicitly passes `Constant::OmittedArg`, demote that parameter to Boxed.
        demote_omitted_direct_call_params(self.program, &top_level_funcs, &mut funcs);

        // Interprocedural conservative fixed-point `can_throw` analysis.
        compute_can_throw(self.program, &top_level_funcs, &mut funcs);

        let mut trampoline_funcs: Vec<CompiledFuncId> = self
            .trampoline_keys
            .into_iter()
            .filter_map(|k| func_id_map.get(&k).copied())
            .collect();
        trampoline_funcs.sort_unstable();
        trampoline_funcs.dedup();

        let raw_func_values: Vec<FuncId> = self
            .raw_func_values
            .into_iter()
            .filter(|fid| top_level_funcs.contains_key(fid))
            .collect();

        let concurrency_types = ConcurrencyTypes {
            plan_class: self
                .concurrency_types
                .plan_class
                .filter(|t| self.seen_types.contains(t)),
            future_state_enum: self
                .concurrency_types
                .future_state_enum
                .filter(|t| self.seen_types.contains(t)),
            cancel_token_class: self
                .concurrency_types
                .cancel_token_class
                .filter(|t| self.seen_types.contains(t)),
            semaphore_class: self
                .concurrency_types
                .semaphore_class
                .filter(|t| self.seen_types.contains(t)),
            permit_class: self
                .concurrency_types
                .permit_class
                .filter(|t| self.seen_types.contains(t)),
        };

        let well_known = WellKnownTypes {
            classes: self
                .well_known
                .classes
                .map(|opt| opt.filter(|t| self.seen_types.contains(t))),
            ordering_enum: self
                .well_known
                .ordering_enum
                .filter(|t| self.seen_types.contains(t)),
        };

        let ops_types = OpsTypes {
            ordering_enum: self
                .ops_types
                .ordering_enum
                .filter(|t| self.seen_types.contains(t)),
            compare_iface: self
                .ops_types
                .compare_iface
                .filter(|t| self.seen_types.contains(t)),
            equals_iface: self
                .ops_types
                .equals_iface
                .filter(|t| self.seen_types.contains(t)),
            hasher_iface: self
                .ops_types
                .hasher_iface
                .filter(|t| self.seen_types.contains(t)),
            default_hasher_class: self
                .ops_types
                .default_hasher_class
                .filter(|t| self.seen_types.contains(t)),
            default_hasher_new: self
                .ops_types
                .default_hasher_new
                .filter(|f| self.bep092_rust_fns.contains(f)),
            default_hasher_write: self
                .ops_types
                .default_hasher_write
                .filter(|f| self.bep092_rust_fns.contains(f)),
            default_hasher_finish: self
                .ops_types
                .default_hasher_finish
                .filter(|f| self.bep092_rust_fns.contains(f)),
            binary_op_ifaces: self
                .ops_types
                .binary_op_ifaces
                .map(|opt| opt.filter(|t| self.seen_types.contains(t))),
        };

        let types: Vec<TypeDefId> = self.seen_types.into_iter().collect();

        let strings: Vec<String> = self.strings.into_iter().collect();
        let string_map: FxHashMap<String, usize> = strings
            .iter()
            .enumerate()
            .map(|(i, s)| (s.clone(), i))
            .collect();

        let raw_bytes: Vec<Vec<u8>> = self.raw_bytes.into_iter().collect();
        let raw_bytes_map: FxHashMap<Vec<u8>, usize> = raw_bytes
            .iter()
            .enumerate()
            .map(|(i, b)| (b.clone(), i))
            .collect();

        let static_types: Vec<TypeKey> = self.static_types.into_iter().collect();
        let static_type_map: FxHashMap<TypeKey, usize> = static_types
            .iter()
            .enumerate()
            .map(|(i, k)| (k.clone(), i))
            .collect();

        let interface_rules: FxHashMap<TypeDefId, Vec<usize>> = self
            .interface_rules
            .into_iter()
            .map(|(tid, set)| (tid, set.into_iter().collect()))
            .collect();

        let mut bep092_rust_fns: Vec<Bep092RustFnSpec> =
            Vec::with_capacity(self.bep092_rust_fns.len());
        let mut bep092_rust_fn_map: FxHashMap<FuncId, usize> = FxHashMap::default();
        let mut unmapped_bep092_rust_fns: FxHashSet<FuncId> = FxHashSet::default();
        for fid in self.bep092_rust_fns {
            if let Some(spec) = resolve_bep092_rust_fn_spec(self.program, fid) {
                let idx = bep092_rust_fns.len();
                bep092_rust_fn_map.insert(fid, idx);
                bep092_rust_fns.push(spec);
            } else {
                unmapped_bep092_rust_fns.insert(fid);
            }
        }

        let needs_io_runtime = self
            .needed_rust_crate_targets
            .iter()
            .any(|c| c.is_stdlib && ASYNC_IO_STD_CRATES.contains(&c.crate_name.as_str()));
        let needed_rust_crate_targets: Vec<crate::NeededRustCrate> =
            self.needed_rust_crate_targets.into_iter().collect();

        ReachableSet {
            funcs,
            func_id_map,
            top_level_funcs,
            bep092_rust_fns,
            bep092_rust_fn_map,
            unmapped_bep092_rust_fns,
            needs_native_async: self.needs_native_async,
            trampoline_funcs,
            raw_func_values,
            types,
            concurrency_types,
            well_known,
            ops_types,
            needs_io_runtime,
            needed_rust_crates: self.needed_rust_crates,
            needed_rust_crate_targets,
            class_hooks: self.class_hooks,
            interface_rules,
            init_funcs,
            strings,
            string_map,
            raw_bytes,
            raw_bytes_map,
            static_types,
            static_type_map,
        }
    }
}

/// Renders a human-readable display name for a [`FuncKey`] inside `program`.
pub(crate) fn format_func_display_name(
    program: &LinkedMirProgram,
    pkg_idx: baml_mir_linker::PackageIdx,
    key: &FuncKey,
) -> String {
    let pkg_name = program.package(pkg_idx).display_name.as_str();
    match key {
        FuncKey::Free(wire) => {
            if wire.namespace().is_empty() {
                wire.name().to_string()
            } else {
                let ns: Vec<&str> = wire
                    .namespace()
                    .iter()
                    .map(baml_base::Name::as_str)
                    .collect();
                format!("{}.{}", ns.join("."), wire.name())
            }
        }
        FuncKey::Method { class, name } => {
            let (_, td) = program.type_def(*class);
            format!("{}.{name}", td.name)
        }
        FuncKey::InterfaceDefault { interface, name } => {
            let (_, td) = program.type_def(*interface);
            format!("{}.{name}", td.name)
        }
        FuncKey::ImplMethod { impl_key, name, .. } => {
            let (_, td) = program.type_def(impl_key.interface);
            format!("impl<{}>.{name}", td.name)
        }
        FuncKey::GlobalInit(gid) => {
            let (_, lg) = program.global(*gid);
            format!("{pkg_name}.$global_init.{}", lg.name)
        }
        FuncKey::PackageInit => format!("{pkg_name}.$init"),
        FuncKey::TestInit => format!("{pkg_name}.$test_init"),
    }
}

/// Strictly matches a scalar `(TyTemplate, RuntimeTy)` pair to an unboxed
/// call-boundary ABI; all unions, optionals, literals, generics, and heap
/// types stay `CallValAbi::Boxed`.
fn strict_scalar_call_abi(tmpl: &TyTemplate, local_ty: &RuntimeTy) -> CallValAbi {
    match (tmpl, local_ty) {
        (TyTemplate::Int, RuntimeTy::Int) => CallValAbi::Int,
        (TyTemplate::Float, RuntimeTy::Float) => CallValAbi::Float,
        (TyTemplate::Bool, RuntimeTy::Bool) => CallValAbi::Bool,
        _ => CallValAbi::Boxed,
    }
}

fn place_root_local(place: &Place) -> Option<Local> {
    match place {
        Place::Local(l) => Some(*l),
        Place::Deref(baml_bcu::mir::CellId::Local(l)) => Some(*l),
        Place::Field { base, .. } | Place::Index { base, .. } => place_root_local(base),
        Place::Capture(_) | Place::Deref(baml_bcu::mir::CellId::Capture(_)) => None,
    }
}

/// Returns `true` if any statement in `body` tests `local` via `Rvalue::IsOmitted`.
fn body_tests_local_omitted(body: &MirFunctionBody, local: Local) -> bool {
    body.blocks.iter().any(|bb| {
        bb.statements.iter().any(|stmt| {
            matches!(
                &stmt.kind,
                StatementKind::Assign {
                    value: Rvalue::IsOmitted(place),
                    ..
                } if place_root_local(place) == Some(local)
            )
        })
    })
}

/// Computes conservative initial `(param_abis, ret_abi)` for a single bytecode
/// function. Any defaulted, potentially-omitted, non-scalar, or class-hook
/// parameter stays `CallValAbi::Boxed`.
fn compute_initial_call_abi(
    mir_func: &MirFunction,
    body: &MirFunctionBody,
    is_class_hook: bool,
) -> (Vec<CallValAbi>, CallValAbi) {
    let mut param_abis = vec![CallValAbi::Boxed; mir_func.arity];
    let Some(sig) = &mir_func.signature else {
        return (param_abis, CallValAbi::Boxed);
    };

    if !is_class_hook {
        for (i, slot) in param_abis.iter_mut().enumerate() {
            let local_idx = 1 + i;
            if i < sig.param_types.len()
                && sig.param_has_default.get(i) == Some(&false)
                && local_idx < body.locals.len()
                && !body.locals[local_idx].maybe_omitted
            {
                let candidate =
                    strict_scalar_call_abi(&sig.param_types[i], &body.locals[local_idx].ty);
                if candidate != CallValAbi::Boxed
                    && !body_tests_local_omitted(body, Local(local_idx))
                {
                    *slot = candidate;
                }
            }
        }
    }

    let ret_abi = if let Some(ret_local) = body.locals.first() {
        strict_scalar_call_abi(&sig.return_type, &ret_local.ty)
    } else {
        CallValAbi::Boxed
    };

    (param_abis, ret_abi)
}

/// Resolves a direct-call `FuncId` to its [`CompiledFuncId`], if it targets a
/// reachable bytecode function.
fn resolve_direct_bytecode_callee(
    program: &LinkedMirProgram,
    top_level_funcs: &FxHashMap<FuncId, CompiledFuncId>,
    fid: FuncId,
) -> Option<CompiledFuncId> {
    let (_, lf) = program.func(fid);
    match &lf.body.kind {
        MirFunctionKind::Bytecode(_) => top_level_funcs.get(&fid).copied(),
        MirFunctionKind::Builtin { .. } => None,
    }
}

/// Demotes any callee parameter to `CallValAbi::Boxed` if any reachable direct
/// call site omits it or passes `Constant::OmittedArg`.
fn demote_omitted_direct_call_params(
    program: &LinkedMirProgram,
    top_level_funcs: &FxHashMap<FuncId, CompiledFuncId>,
    funcs: &mut [CompiledFuncSpec],
) {
    let mut demotions: Vec<(CompiledFuncId, usize)> = Vec::new();
    for spec in funcs.iter() {
        let body = spec.mir_body(program);
        for bb in &body.blocks {
            let Some(Terminator::Call {
                has_trace,
                callee,
                args,
                ntypeargs,
                ..
            }) = &bb.terminator
            else {
                continue;
            };
            let Operand::Constant(
                Constant::Function(fid)
                | Constant::GenericFunction { func: fid, .. }
                | Constant::GlobalInitializer(fid),
            ) = callee
            else {
                continue;
            };
            let Some(callee_compiled_func_id) =
                resolve_direct_bytecode_callee(program, top_level_funcs, *fid)
            else {
                continue;
            };
            let effective_len = args.len().saturating_sub(usize::from(*has_trace));
            let value_arg_ops = &args[(*ntypeargs).min(effective_len)..effective_len];
            let callee_arity = funcs[callee_compiled_func_id.as_usize()].arity;
            for i in 0..callee_arity {
                if i >= value_arg_ops.len()
                    || matches!(value_arg_ops[i], Operand::Constant(Constant::OmittedArg))
                {
                    demotions.push((callee_compiled_func_id, i));
                }
            }
        }
    }
    for (compiled_func_id, p_idx) in demotions {
        funcs[compiled_func_id.as_usize()].param_abis[p_idx] = CallValAbi::Boxed;
    }
}

fn place_has_index(place: &Place) -> bool {
    match place {
        Place::Index { .. } => true,
        Place::Field { base, .. } => place_has_index(base),
        Place::Local(_) | Place::Capture(_) | Place::Deref(_) => false,
    }
}

fn operand_has_index(op: &Operand) -> bool {
    match op {
        Operand::Copy(p) | Operand::Move(p) => place_has_index(p),
        Operand::Constant(_) => false,
    }
}

/// Returns `true` if lowering `rvalue` can raise an exception.
fn rvalue_can_throw(rvalue: &Rvalue) -> bool {
    match rvalue {
        Rvalue::Use(op)
        | Rvalue::Narrow(op)
        | Rvalue::Widen(op)
        | Rvalue::UnaryOp { operand: op, .. }
        | Rvalue::Convert { operand: op, .. }
        | Rvalue::IsTypeTag { operand: op, .. }
        | Rvalue::MakeGenericFunctionFromValue { value: op, .. } => operand_has_index(op),

        Rvalue::IsOmitted(p)
        | Rvalue::Take(p)
        | Rvalue::Discriminant(p)
        | Rvalue::TypeTag(p)
        | Rvalue::Len(p) => place_has_index(p),

        Rvalue::IsType { operand, .. } => operand_has_index(operand),

        Rvalue::BinaryOp {
            op,
            kind,
            left,
            right,
        } => {
            if operand_has_index(left) || operand_has_index(right) {
                return true;
            }
            matches!(
                (kind, op),
                (
                    OperandKind::Int | OperandKind::Bigint,
                    BinOp::Div | BinOp::Mod | BinOp::Shl | BinOp::Shr,
                )
            )
        }

        Rvalue::ConcatStrings(ops) | Rvalue::Array(_, ops) => ops.iter().any(operand_has_index),

        Rvalue::Map(_, _, _) | Rvalue::VirtualFieldAccess { .. } => true,

        Rvalue::Aggregate { fields, .. } => fields.iter().any(operand_has_index),

        Rvalue::MakeClosure { captures, .. } => captures.iter().any(operand_has_index),
        Rvalue::MakeBoundMethod { receiver, .. } => operand_has_index(receiver),

        Rvalue::LoadType { .. }
        | Rvalue::MakeGenericFunction { .. }
        | Rvalue::TraceHookSettings { .. }
        | Rvalue::Uint8Array(_) => false,

        Rvalue::SatisfiesBound { .. }
        | Rvalue::MakeVirtualBoundMethod { .. }
        | Rvalue::MakeVirtualFunction { .. }
        | Rvalue::CurrentPackage => true,

        // `deep_copy` panics when a copied map key cannot be rehashed.
        Rvalue::Heap { op, args } => {
            matches!(op, InlineHeapOp::Alloc(AllocHeapOp::DeepCopy))
                || args.iter().any(operand_has_index)
        }
    }
}

/// Computes local `can_throw` for `spec` and populates `direct_callees` with
/// all direct bytecode callees invoked by `spec`.
fn analyze_func_local_can_throw(
    program: &LinkedMirProgram,
    top_level_funcs: &FxHashMap<FuncId, CompiledFuncId>,
    spec: &CompiledFuncSpec,
    direct_callees: &mut Vec<CompiledFuncId>,
) -> bool {
    let body = spec.mir_body(program);
    let mut throws = false;

    // Any function that emits a prologue stack-limit check (`needs_prologue_check`,
    // i.e., any function containing calls or loops) can throw `StackOverflow` from
    // `baml_rt_safepoint_or_overflow`. Pure call-free, loop-free leaf functions
    // skip the prologue check and can remain `can_throw = false`.
    if crate::lower::analyze_safepoint_points(body).needs_prologue_check {
        throws = true;
    }

    for bb in &body.blocks {
        for stmt in &bb.statements {
            match &stmt.kind {
                StatementKind::Assign { destination, value } => {
                    if place_has_index(destination) || rvalue_can_throw(value) {
                        throws = true;
                    }
                }
                StatementKind::StoreGlobal { value, .. } => {
                    if operand_has_index(value) {
                        throws = true;
                    }
                }
                StatementKind::VirtualFieldStore { .. } => {
                    throws = true;
                }
                StatementKind::Intrinsic { op, args } => {
                    if matches!(op, IntrinsicOp::Log(_)) || args.iter().any(operand_has_index) {
                        throws = true;
                    }
                }
                StatementKind::FreshCell { .. } | StatementKind::Drop(_) | StatementKind::Nop => {}
            }
        }

        if let Some(term) = &bb.terminator {
            match term {
                Terminator::Throw { .. }
                | Terminator::Rethrow { .. }
                | Terminator::CallValue { .. }
                | Terminator::VirtualCall { .. }
                | Terminator::Spawn { .. }
                | Terminator::Await { .. }
                | Terminator::HeapCall { .. } => {
                    throws = true;
                }
                Terminator::Branch { condition, .. } => {
                    if operand_has_index(condition) {
                        throws = true;
                    }
                }
                Terminator::NarrowBind { source, .. } => {
                    if operand_has_index(source) {
                        throws = true;
                    }
                }
                Terminator::Switch { discriminant, .. } => {
                    if operand_has_index(discriminant) {
                        throws = true;
                    }
                }
                Terminator::Call {
                    callee,
                    args,
                    destination,
                    ..
                } => {
                    if place_has_index(destination) || args.iter().any(operand_has_index) {
                        throws = true;
                    }
                    match callee {
                        Operand::Constant(
                            Constant::Function(fid)
                            | Constant::GenericFunction { func: fid, .. }
                            | Constant::GlobalInitializer(fid),
                        ) => {
                            if let Some(callee_compiled_func_id) =
                                resolve_direct_bytecode_callee(program, top_level_funcs, *fid)
                            {
                                direct_callees.push(callee_compiled_func_id);
                            } else {
                                let (_, lf) = program.func(*fid);
                                match &lf.body.kind {
                                    MirFunctionKind::Builtin { rust: Some(_), .. } => {
                                        let is_bare_infallible = resolve_bep092_rust_fn_spec(
                                            program, *fid,
                                        )
                                        .is_some_and(|s| {
                                            matches!(
                                                s.abi,
                                                Bep092CallAbi::BareScalar {
                                                    catch_unwind: false,
                                                    ..
                                                }
                                            )
                                        });
                                        if !is_bare_infallible {
                                            throws = true;
                                        }
                                    }
                                    MirFunctionKind::Builtin { .. }
                                    | MirFunctionKind::Bytecode(_) => {
                                        // Unreachable or missing callee: stay conservative.
                                        throws = true;
                                    }
                                }
                            }
                        }
                        _ => {
                            // Indirect call through Terminator::Call.
                            throws = true;
                        }
                    }
                }
                Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {}
            }
        }
    }

    throws
}

/// Conservative monotone fixed-point pass computing `spec.can_throw` across all
/// reachable compiled functions.
fn compute_can_throw(
    program: &LinkedMirProgram,
    top_level_funcs: &FxHashMap<FuncId, CompiledFuncId>,
    funcs: &mut [CompiledFuncSpec],
) {
    let mut can_throw = vec![false; funcs.len()];
    let mut direct_edges: Vec<Vec<CompiledFuncId>> = vec![Vec::new(); funcs.len()];

    for (idx, spec) in funcs.iter().enumerate() {
        can_throw[idx] =
            analyze_func_local_can_throw(program, top_level_funcs, spec, &mut direct_edges[idx]);
    }

    loop {
        let mut changed = false;
        for (caller_idx, callees) in direct_edges.iter().enumerate() {
            if can_throw[caller_idx] {
                continue;
            }
            if callees.iter().any(|&callee| can_throw[callee.as_usize()]) {
                can_throw[caller_idx] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    for (spec, throws) in funcs.iter_mut().zip(can_throw) {
        spec.can_throw = throws;
    }
}

fn tmpl_bep092_scalar(tmpl: &TyTemplate) -> Option<Bep092ScalarKind> {
    match tmpl {
        TyTemplate::Int => Some(Bep092ScalarKind::Int),
        TyTemplate::Float | TyTemplate::Literal(Literal::Float(_), _) => {
            Some(Bep092ScalarKind::Float)
        }
        TyTemplate::Bool => Some(Bep092ScalarKind::Bool),
        TyTemplate::Null => Some(Bep092ScalarKind::Null),
        TyTemplate::Union(members)
            if !members.is_empty() && members.iter().all(|m| matches!(m, TyTemplate::Null)) =>
        {
            Some(Bep092ScalarKind::Null)
        }
        _ => None,
    }
}

fn tmpl_throws_is_never(tmpl: &TyTemplate) -> bool {
    match tmpl {
        TyTemplate::Never => true,
        TyTemplate::Union(members) => members.iter().all(tmpl_throws_is_never),
        _ => false,
    }
}

/// Resolves the BEP-092 C symbol name and calling convention for a reachable
/// non-language-package `rust function` (or any `rust function` without a legacy VM key).
pub(crate) fn resolve_bep092_rust_fn_spec(
    program: &LinkedMirProgram,
    fid: FuncId,
) -> Option<Bep092RustFnSpec> {
    let (pkg_idx, lf) = program.func(fid);
    let MirFunctionKind::Builtin {
        rust: Some(rust_meta),
        ..
    } = &lf.body.kind
    else {
        return None;
    };
    if matches!(
        classify_bep092_dispatch(program, *pkg_idx, lf, rust_meta),
        Bep092Dispatch::NotBep092 | Bep092Dispatch::NativeIntrinsic
    ) {
        return None;
    }
    let pkg_sym_id = crate::rodata::package_symbol_id(program.package(*pkg_idx));
    let (symbol_name, is_enclosing_rust_class) = match &lf.key {
        FuncKey::Free(wire) => {
            let ns: Vec<String> = wire
                .namespace()
                .iter()
                .map(|n| n.as_str().to_string())
                .collect();
            (
                mangle_rust_free_fn(&pkg_sym_id, &ns, wire.name().as_str()),
                false,
            )
        }
        FuncKey::Method { class, name } => {
            let (_, td) = program.type_def(*class);
            let is_rust_cls = matches!(&td.decl, LocalTypeDecl::Class(cls) if cls.rust.is_some());
            let ns: Vec<String> = td
                .namespace
                .iter()
                .map(|n| n.as_str().to_string())
                .collect();
            (
                mangle_rust_method(&pkg_sym_id, &ns, td.name.as_str(), name.as_str()),
                is_rust_cls,
            )
        }
        _ => return None,
    };

    let is_stdlib = matches!(program.package(*pkg_idx).kind, PackageKind::Language(_));
    let abi = resolve_bep092_abi(
        rust_meta,
        lf.body.signature.as_ref(),
        is_enclosing_rust_class,
        is_stdlib,
    );
    // Route hot non-blocking `std_net` TCP data-plane methods to their optimistic
    // immediate-completion fast-path shims (`0` Box, `0` Vec copy, `0` SwitchFrame
    // when kernel buffers are ready; falls back seamlessly to the standard glue shim
    // on `WouldBlock` or active task cancellation).
    let symbol_name = match symbol_name.as_str() {
        "__baml_rust_M_4_baml_1_3_net_9_TcpStream_6__uread" => {
            "baml_std_net_tcp_read_fast".to_string()
        }
        "__baml_rust_M_4_baml_1_3_net_9_TcpStream_13__uwrite_usome" => {
            "baml_std_net_tcp_write_some_fast".to_string()
        }
        _ => symbol_name,
    };
    Some(Bep092RustFnSpec {
        fid,
        symbol_name,
        abi,
    })
}

fn resolve_bep092_abi(
    rust_meta: &RustFnMeta,
    sig: Option<&baml_bcu::mir::RuntimeSignature>,
    is_enclosing_rust_class: bool,
    is_stdlib: bool,
) -> Bep092CallAbi {
    let is_async = rust_meta.directives.has(RustDirective::Async);
    let explicit_gc = rust_meta.directives.has(RustDirective::Gc);
    let type_arity = sig.map_or(0, |s| s.type_param_names.len());

    if is_async {
        return Bep092CallAbi::Async { type_arity };
    }

    // Stdlib scalar sync fns use direct `BareScalar { catch_unwind: false }` (no `BamlCtx`).
    // Non-stdlib scalar sync fns use lightweight `BareScalar { catch_unwind: true }`:
    // `(ctx: *mut OSWorker, scalar_args...) -> scalar_ret` with `catch_bare_scalar`
    // (`std::panic::catch_unwind` only, no `RootMarkGuard` or `RawVal` boxing) so user
    // `panic!()` unwinds cleanly into a BAML `UserPanic` instead of aborting.
    if let Some(sig) = sig
        && !explicit_gc
        && type_arity == 0
        && tmpl_throws_is_never(&sig.throws_type)
    {
        let has_self_param = sig.param_names.first().is_some_and(|p| p == "self");
        let is_rust_class_self_method = is_enclosing_rust_class && has_self_param;
        if !is_rust_class_self_method && let Some(ret) = tmpl_bep092_scalar(&sig.return_type) {
            let mut params = Vec::with_capacity(sig.param_types.len());
            let mut all_bare_params = true;
            for pty in &sig.param_types {
                match tmpl_bep092_scalar(pty) {
                    Some(
                        kind @ (Bep092ScalarKind::Int
                        | Bep092ScalarKind::Float
                        | Bep092ScalarKind::Bool),
                    ) => params.push(kind),
                    _ => {
                        all_bare_params = false;
                        break;
                    }
                }
            }
            if all_bare_params {
                return Bep092CallAbi::BareScalar {
                    params,
                    ret,
                    catch_unwind: !is_stdlib,
                };
            }
        }
    }

    Bep092CallAbi::MarshaledSync { type_arity }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_union_keys_flattens_optional_of_union_and_nested_unions() {
        // `(int | string)?` represented as `Optional(Union([Int, String]))` must
        // flatten to `Union([Int, String, Null])` (never nested `Union([Union(..), Null])`).
        let opt_union =
            normalize_union_keys(vec![TypeKey::Optional(Box::new(TypeKey::Union(vec![
                TypeKey::Int,
                TypeKey::String,
            ])))]);
        assert_eq!(
            opt_union,
            TypeKey::Union(vec![TypeKey::Int, TypeKey::String, TypeKey::Null])
        );

        // `(int | string) | null` produces the exact same canonical key.
        let union_with_null = normalize_union_keys(vec![
            TypeKey::Union(vec![TypeKey::Int, TypeKey::String]),
            TypeKey::Null,
        ]);
        assert_eq!(union_with_null, opt_union);

        // Deeply nested `((int | string)? | (bool | int)?) | string` flattens and deduplicates.
        let nested = normalize_union_keys(vec![
            TypeKey::Optional(Box::new(TypeKey::Union(vec![
                TypeKey::Int,
                TypeKey::String,
            ]))),
            TypeKey::Union(vec![
                TypeKey::Optional(Box::new(TypeKey::Union(vec![TypeKey::Bool, TypeKey::Int]))),
                TypeKey::Optional(Box::new(TypeKey::Optional(Box::new(TypeKey::String)))),
            ]),
        ]);
        assert_eq!(
            nested,
            TypeKey::Union(vec![
                TypeKey::Int,
                TypeKey::String,
                TypeKey::Bool,
                TypeKey::Null,
            ])
        );

        // Single non-null member with null stays `Optional(T)`.
        let single_opt = normalize_union_keys(vec![TypeKey::Optional(Box::new(
            TypeKey::Optional(Box::new(TypeKey::Int)),
        ))]);
        assert_eq!(single_opt, TypeKey::Optional(Box::new(TypeKey::Int)));
    }

    #[test]
    fn reflect_call_any_is_native_intrinsic_not_unimplemented() {
        use baml_base::{ClaimedIdentity, LangPackage, Name, RustDirectives};
        use baml_bcu::{
            BcuMeta, FuncKey, LocalClassDecl, LocalFunc, LocalTypeDecl, LocalTypeDef,
            PackageInterface, TypeDefId,
            mir::{
                BasicBlock, BlockId, BuiltinKind, Constant, FunctionOrigin, Local, LocalDecl,
                MirFunction, MirFunctionBody, MirFunctionKind, Operand, Place, RuntimeTy,
                RustFnMeta, Terminator,
            },
        };
        use baml_mir_linker::{LinkedPackage, PackageIdx, PackageKind};
        use baml_type::{CallLayout, ClassCrossing, WireName, wire::Digest};

        let make_program = |rust_meta: Option<RustFnMeta>| {
            let call_any_fid = FuncId::new(1);

            let mut bb0 = BasicBlock::new(BlockId(0));
            bb0.terminator = Some(Terminator::Call {
                has_trace: false,
                callee: Operand::Constant(Constant::Function(call_any_fid)),
                args: Vec::new(),
                ntypeargs: 0,
                destination: Place::Local(Local(0)),
                target: BlockId(1),
                unwind: None,
            });
            let mut bb1 = BasicBlock::new(BlockId(1));
            bb1.terminator = Some(Terminator::Return);

            let main_fn = LocalFunc {
                key: FuncKey::Free(WireName::own(Vec::new(), Name::new("main"))),
                file: None,
                body: MirFunction {
                    arity: 0,
                    span: None,
                    kind: MirFunctionKind::Bytecode(MirFunctionBody {
                        blocks: vec![bb0, bb1],
                        entry: BlockId(0),
                        locals: vec![LocalDecl {
                            name: None,
                            ty: RuntimeTy::Null,
                            span: None,
                            scope_span: None,
                            is_captured: false,
                            maybe_omitted: false,
                            checked_unknown: false,
                        }],
                        captures: Vec::new(),
                    }),
                    lambdas: Vec::new(),
                    synthetic: None,
                    scoped_type_params: Vec::new(),
                    layout: CallLayout::positional(0),
                    signature: None,
                    origin: FunctionOrigin::UserDefined,
                    body_meta: None,
                    trace_passthrough: false,
                    has_trace_hook: false,
                    inline_scopes: Vec::new(),
                },
            };

            let call_any_fn = LocalFunc {
                key: FuncKey::Free(WireName::own(Vec::new(), Name::new("call_any"))),
                file: None,
                body: MirFunction {
                    arity: 2,
                    span: None,
                    kind: MirFunctionKind::Builtin {
                        kind: BuiltinKind::Vm,
                        native_key__vm_only: Some("reflect.call_any".to_string()),
                        rust: rust_meta,
                    },
                    lambdas: Vec::new(),
                    synthetic: None,
                    scoped_type_params: Vec::new(),
                    layout: CallLayout::positional(2),
                    signature: None,
                    origin: FunctionOrigin::Builtin,
                    body_meta: None,
                    trace_passthrough: false,
                    has_trace_hook: false,
                    inline_scopes: Vec::new(),
                },
            };

            let reflect_type_def = LocalTypeDef {
                namespace: Vec::new(),
                name: Name::new("Type"),
                decl: LocalTypeDecl::Class(LocalClassDecl {
                    fields: Vec::new(),
                    description: None,
                    alias: None,
                    docstring: None,
                    stream_done: false,
                    redact: false,
                    is_panic: false,
                    declared_crossing: ClassCrossing::Fields,
                    media: None,
                    rust_type__vm_only: None,
                    rust: None,
                    generic_param_count: 0,
                    methods: Vec::new(),
                    cleanup: None,
                }),
            };

            let empty_meta = || BcuMeta {
                claimed: ClaimedIdentity::default(),
                compiler_version: String::new(),
                dependencies: Vec::new(),
                rows: PackageInterface::default(),
            };

            LinkedMirProgram {
                packages: vec![
                    LinkedPackage {
                        idx: PackageIdx::new(0),
                        display_name: Name::new("user"),
                        kind: PackageKind::Ordinary,
                        edges: Vec::new(),
                        meta_digest: Digest::default(),
                        module_digest: Digest::default(),
                        meta: empty_meta(),
                        file_range: 0..0,
                        type_def_range: 0..0,
                        global_range: 0..0,
                        func_range: 0..1,
                        global_init_order: Vec::new(),
                        init_func: None,
                        test_init: None,
                    },
                    LinkedPackage {
                        idx: PackageIdx::new(1),
                        display_name: Name::new("reflect"),
                        kind: PackageKind::Language(LangPackage::Reflect),
                        edges: Vec::new(),
                        meta_digest: Digest::default(),
                        module_digest: Digest::default(),
                        meta: empty_meta(),
                        file_range: 0..0,
                        type_def_range: 0..1,
                        global_range: 0..0,
                        func_range: 1..2,
                        global_init_order: Vec::new(),
                        init_func: None,
                        test_init: None,
                    },
                ],
                init_order: Vec::new(),
                root_package: PackageIdx::new(0),
                files: Vec::new(),
                type_defs: vec![(PackageIdx::new(1), reflect_type_def)],
                globals: Vec::new(),
                funcs: vec![
                    (PackageIdx::new(0), main_fn),
                    (PackageIdx::new(1), call_any_fn),
                ],
                impl_rules: Vec::new(),
                well_known_types: Vec::new(),
            }
        };

        // Case 1: `reflect.call_any` declared as `rust function` (MirFunctionKind::Builtin { rust: Some(..) }).
        let rust_meta = RustFnMeta {
            crate_name: None,
            directives: RustDirectives::default(),
        };
        let prog_rust = make_program(Some(rust_meta.clone()));
        let (pkg_idx, lf) = prog_rust.func(FuncId::new(1));
        assert_eq!(
            classify_bep092_dispatch(&prog_rust, *pkg_idx, lf, &rust_meta),
            Bep092Dispatch::NativeIntrinsic,
        );
        assert!(resolve_bep092_rust_fn_spec(&prog_rust, FuncId::new(1)).is_none());

        let roots = CompileRoots::root_package(&prog_rust);
        let reach = analyze(&prog_rust, &roots);
        assert!(
            reach.try_raw_bytes_index(b"reflect.call_any").is_none(),
            "reflect.call_any must not be registered as an unimplemented native builtin"
        );
        assert!(reach.bep092_rust_fns.is_empty());
        assert!(reach.unmapped_bep092_rust_fns.is_empty());
        assert!(
            reach.types.contains(&TypeDefId::new(0)),
            "reflect.call_any must seed reflect package types"
        );

        // Case 2: `reflect.call_any` with `rust: None` metadata is also never unimplemented.
        let prog_builtin = make_program(None);
        let roots_builtin = CompileRoots::root_package(&prog_builtin);
        let reach_builtin = analyze(&prog_builtin, &roots_builtin);
        assert!(
            reach_builtin
                .try_raw_bytes_index(b"reflect.call_any")
                .is_none(),
            "reflect.call_any (rust: None) must not be registered as an unimplemented native builtin"
        );
        assert!(reach_builtin.types.contains(&TypeDefId::new(0)));
    }

    #[test]
    fn bep092_scalar_and_abi_enforce_literal_unit_and_non_stdlib_unwind_safety() {
        use baml_base::RustDirectives;
        use baml_bcu::mir::RuntimeSignature;
        use baml_type::Freshness;

        // `Literal::Int` and `Literal::Bool` lower to `LiteralUnit` in `baml_rust_workspace`
        // and must NOT use `BareScalar`.
        assert_eq!(
            tmpl_bep092_scalar(&TyTemplate::Int),
            Some(Bep092ScalarKind::Int)
        );
        assert_eq!(
            tmpl_bep092_scalar(&TyTemplate::Bool),
            Some(Bep092ScalarKind::Bool)
        );
        assert_eq!(
            tmpl_bep092_scalar(&TyTemplate::Literal(Literal::Int(42), Freshness::Regular)),
            None
        );
        assert_eq!(
            tmpl_bep092_scalar(&TyTemplate::Literal(
                Literal::Bool(true),
                Freshness::Regular
            )),
            None
        );
        assert_eq!(
            tmpl_bep092_scalar(&TyTemplate::Literal(
                Literal::Float("1.5".to_string()),
                Freshness::Regular
            )),
            Some(Bep092ScalarKind::Float)
        );

        let rust_meta = RustFnMeta {
            crate_name: None,
            directives: RustDirectives::NONE,
        };
        let scalar_sig = RuntimeSignature {
            param_names: vec!["x".to_string()],
            param_types: vec![TyTemplate::Int],
            param_has_default: vec![false],
            return_type: TyTemplate::Int,
            throws_type: TyTemplate::Never,
            docstring: None,
            display_type_params: Vec::new(),
            type_param_names: Vec::new(),
            generic_param_bounds: Vec::new(),
            display_param_types: vec!["int".to_string()],
            display_return_type: "int".to_string(),
        };

        // Stdlib sync scalar fn keeps direct `BareScalar { catch_unwind: false }`.
        assert_eq!(
            resolve_bep092_abi(&rust_meta, Some(&scalar_sig), false, true),
            Bep092CallAbi::BareScalar {
                params: vec![Bep092ScalarKind::Int],
                ret: Bep092ScalarKind::Int,
                catch_unwind: false,
            }
        );

        // Non-stdlib sync scalar fn uses lightweight `BareScalar { catch_unwind: true }`.
        assert_eq!(
            resolve_bep092_abi(&rust_meta, Some(&scalar_sig), false, false),
            Bep092CallAbi::BareScalar {
                params: vec![Bep092ScalarKind::Int],
                ret: Bep092ScalarKind::Int,
                catch_unwind: true,
            }
        );
    }

    #[test]
    fn user_rust_crate_targets_guard_io_runtime_and_seed_local_types() {
        use baml_base::{ClaimedIdentity, Name, RustDirectives};
        use baml_bcu::{
            BcuMeta, LocalClassDecl, LocalEnumDecl, LocalEnumVariant, LocalFunc, LocalTypeDef,
            PackageInterface,
            mir::{
                BasicBlock, BlockId, BuiltinKind, FunctionOrigin, LocalDecl, MirFunction,
                MirFunctionBody, MirFunctionKind, Operand, Place, RuntimeSignature, RuntimeTy,
                Terminator,
            },
        };
        use baml_mir_linker::{LinkedPackage, PackageIdx};
        use baml_type::{CallLayout, ClassCrossing, WireName, wire::Digest};

        // User package declaring a `rust "std_fs"` function (same name as a stdlib IO
        // crate!) plus an unreferenced local Class and Enum.
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.terminator = Some(Terminator::Call {
            has_trace: false,
            callee: Operand::Constant(Constant::Function(FuncId::new(1))),
            args: Vec::new(),
            ntypeargs: 0,
            destination: Place::Local(Local(0)),
            target: BlockId(1),
            unwind: None,
        });
        let mut bb1 = BasicBlock::new(BlockId(1));
        bb1.terminator = Some(Terminator::Return);

        let entry_fn = LocalFunc {
            key: FuncKey::Free(WireName::own(Vec::new(), Name::new("entry"))),
            file: None,
            body: MirFunction {
                arity: 0,
                span: None,
                kind: MirFunctionKind::Bytecode(MirFunctionBody {
                    blocks: vec![bb0, bb1],
                    entry: BlockId(0),
                    locals: vec![LocalDecl {
                        name: None,
                        ty: RuntimeTy::Int,
                        span: None,
                        scope_span: None,
                        is_captured: false,
                        maybe_omitted: false,
                        checked_unknown: false,
                    }],
                    captures: Vec::new(),
                }),
                lambdas: Vec::new(),
                synthetic: None,
                scoped_type_params: Vec::new(),
                layout: CallLayout::positional(0),
                signature: None,
                origin: FunctionOrigin::UserDefined,
                body_meta: None,
                trace_passthrough: false,
                has_trace_hook: false,
                inline_scopes: Vec::new(),
            },
        };

        let user_rust_fn = LocalFunc {
            key: FuncKey::Free(WireName::own(Vec::new(), Name::new("ext_call"))),
            file: None,
            body: MirFunction {
                arity: 0,
                span: None,
                kind: MirFunctionKind::Builtin {
                    kind: BuiltinKind::Vm,
                    native_key__vm_only: None,
                    rust: Some(RustFnMeta {
                        crate_name: Some(Name::new("std_fs")),
                        directives: RustDirectives::NONE,
                    }),
                },
                lambdas: Vec::new(),
                synthetic: None,
                scoped_type_params: Vec::new(),
                layout: CallLayout::positional(0),
                signature: Some(RuntimeSignature {
                    param_names: Vec::new(),
                    param_types: Vec::new(),
                    param_has_default: Vec::new(),
                    return_type: TyTemplate::Int,
                    throws_type: TyTemplate::Never,
                    docstring: None,
                    display_type_params: Vec::new(),
                    type_param_names: Vec::new(),
                    generic_param_bounds: Vec::new(),
                    display_param_types: Vec::new(),
                    display_return_type: "int".to_string(),
                }),
                origin: FunctionOrigin::UserDefined,
                body_meta: None,
                trace_passthrough: false,
                has_trace_hook: false,
                inline_scopes: Vec::new(),
            },
        };

        let local_class = LocalTypeDef {
            namespace: Vec::new(),
            name: Name::new("LocalModel"),
            decl: LocalTypeDecl::Class(LocalClassDecl {
                fields: Vec::new(),
                description: None,
                alias: None,
                docstring: None,
                stream_done: false,
                redact: false,
                is_panic: false,
                declared_crossing: ClassCrossing::Fields,
                media: None,
                rust_type__vm_only: None,
                rust: None,
                generic_param_count: 0,
                methods: Vec::new(),
                cleanup: None,
            }),
        };

        let local_enum = LocalTypeDef {
            namespace: Vec::new(),
            name: Name::new("LocalStatus"),
            decl: LocalTypeDecl::Enum(LocalEnumDecl {
                variants: vec![LocalEnumVariant {
                    name: Name::new("Ok"),
                    description: None,
                    alias: None,
                    docstring: None,
                    skip: false,
                    json_rename: None,
                }],
                description: None,
                alias: None,
                docstring: None,
            }),
        };

        let program = LinkedMirProgram {
            packages: vec![LinkedPackage {
                idx: PackageIdx::new(0),
                display_name: Name::new("my_app"),
                kind: PackageKind::Ordinary,
                edges: Vec::new(),
                meta_digest: Digest::default(),
                module_digest: Digest::default(),
                meta: BcuMeta {
                    claimed: ClaimedIdentity::default(),
                    compiler_version: String::new(),
                    dependencies: Vec::new(),
                    rows: PackageInterface::default(),
                },
                file_range: 0..0,
                type_def_range: 0..2,
                global_range: 0..0,
                func_range: 0..2,
                global_init_order: Vec::new(),
                init_func: None,
                test_init: None,
            }],
            init_order: Vec::new(),
            root_package: PackageIdx::new(0),
            files: Vec::new(),
            type_defs: vec![
                (PackageIdx::new(0), local_class),
                (PackageIdx::new(0), local_enum),
            ],
            globals: Vec::new(),
            funcs: vec![
                (PackageIdx::new(0), entry_fn),
                (PackageIdx::new(0), user_rust_fn),
            ],
            impl_rules: Vec::new(),
            well_known_types: Vec::new(),
        };

        // Compile only `entry` (not `roots.types`) to prove `seed_rust_crate_types`
        // seeds both `LocalModel` and `LocalStatus`.
        let roots = CompileRoots {
            funcs: vec![FuncId::new(0)],
            types: Vec::new(),
            globals: Vec::new(),
        };
        let reach = analyze(&program, &roots);

        assert!(
            !reach.needs_io_runtime,
            "user crate named `std_fs` must not trigger stdlib `needs_io_runtime`"
        );
        assert!(
            reach.needed_rust_crates.is_empty(),
            "user crates must not appear in stdlib-only `needed_rust_crates`"
        );
        assert_eq!(
            reach.needed_rust_crate_targets,
            vec![crate::NeededRustCrate {
                is_stdlib: false,
                package_name: "my_app".to_string(),
                crate_name: "std_fs".to_string(),
            }]
        );
        assert!(reach.types.contains(&TypeDefId::new(0)));
        assert!(reach.types.contains(&TypeDefId::new(1)));
        assert_eq!(
            reach.bep092_rust_fns.len(),
            1,
            "expected one reachable BEP-092 user rust fn"
        );
        assert_eq!(
            reach.bep092_rust_fns[0].abi,
            Bep092CallAbi::BareScalar {
                params: Vec::new(),
                ret: Bep092ScalarKind::Int,
                catch_unwind: true,
            },
            "user sync scalar rust fn must use unwind-safe BareScalar"
        );

        let obj = crate::compile(
            &program,
            &roots,
            None,
            &crate::TargetTriple::host(),
            &crate::CompileOptions::default(),
        )
        .expect("compile user rust program");
        assert_eq!(obj.needed_user_rust_crates().len(), 1);
        assert_eq!(obj.needed_user_rust_crates()[0].crate_name, "std_fs");
        assert!(!obj.needs_io_runtime);
        assert!(
            obj.object
                .windows(b"baml_abi_v6_4a2e8c1b".len())
                .any(|w| w == b"baml_abi_v6_4a2e8c1b"),
            "compiled object must reference link-time ABI guard symbol baml_abi_v6_4a2e8c1b"
        );
    }
}
