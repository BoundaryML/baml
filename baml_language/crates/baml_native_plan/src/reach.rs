//! Deterministic reachability analysis, nested lambda flattening, and static
//! literal/type/hook discovery for a [`LinkedMirProgram`].

use std::{
    borrow::Borrow,
    collections::{BTreeMap, BTreeSet, VecDeque},
    convert::Infallible,
    fmt::Write as _,
    hash::Hash,
    marker::PhantomData,
    ops::{ControlFlow, Deref},
};

use baml_base::{LangPackage, RustDirective};
use baml_bcu::{
    FuncId, FuncKey, GlobalId, LocalFunc, LocalInterfaceDecl, LocalTypeDecl, TypeDefId,
    WellKnownType, mangle_rust_free_fn, mangle_rust_method,
    mir::{
        AggregateKind, AllocHeapOp, BinOp, CellId, Constant, FuncUse, FunctionOrigin, GlobalUse,
        InlineHeapOp, IntrinsicOp, Local, LocalUse, MirFunction, MirFunctionBody, MirFunctionKind,
        MirVisitor, Operand, OperandKind, Place, PlaceUse, RealizedTy, RuntimeSignature, RuntimeTy,
        Rvalue, StatementKind, SwitchKey, Terminator, TyTemplate, TyTemplateInterface, TypeTest,
    },
};
pub use baml_bcu::{RustCallAbi, ScalarAbi};
use baml_mir_linker::{LinkedMirProgram, PackageIdx, PackageKind};
use baml_type::Literal;
use bex2_abi::WellKnownClass;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    CompileRoots,
    heap_ops::{HeapLowering, Lowering, Opnd, ReachHint},
};

type Flow = ControlFlow<Infallible>;
const CONTINUE: Flow = ControlFlow::Continue(());

/// Dense identifier for every compiled function (top-level MIR bytecode
/// function or flattened nested lambda) in the output object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CompiledFuncId(pub u32);

impl CompiledFuncId {
    fn new(idx: usize) -> Self {
        Self(u32::try_from(idx).expect("compiled func count fits u32"))
    }

    #[inline]
    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }
}

/// Canonical, discovery-order-independent identity of a compiled MIR function.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CompiledFuncKey {
    /// A top-level module function in `program.funcs`.
    TopLevel(FuncId),
    /// A nested lambda inside `root` addressed by its index chain `path`.
    Lambda { root: FuncId, path: Vec<usize> },
    /// The child that the linker gave a Rust function, so that the function can
    /// be used as a value. It is called like a top-level function.
    RustValue(FuncId),
}

impl CompiledFuncKey {
    /// The MIR function this key names.
    pub fn resolve<'p>(&self, program: &'p LinkedMirProgram) -> &'p MirFunction {
        match self {
            Self::TopLevel(fid) => &program.func(*fid).1.body,
            Self::Lambda { root, path } => path
                .iter()
                .fold(&program.func(*root).1.body, |f, &idx| &f.lambdas[idx]),
            Self::RustValue(fid) => &program.func(*fid).1.body.lambdas[0],
        }
    }

    pub fn root(&self) -> FuncId {
        match self {
            Self::TopLevel(fid) | Self::Lambda { root: fid, .. } | Self::RustValue(fid) => *fid,
        }
    }
}

/// The id of the top-level function `fid` in the sorted `keys`.
fn top_level_id(keys: &[CompiledFuncKey], fid: FuncId) -> Option<CompiledFuncId> {
    keys.binary_search(&CompiledFuncKey::TopLevel(fid))
        .ok()
        .map(CompiledFuncId::new)
}

/// Call-boundary ABI representation for a single parameter or return value on
/// an internal `CallConv::Tail` BAML function.
///
/// Inside every function body, MIR locals ALWAYS remain uniform GC-tracked
/// `I128` `Value`s; scalar unboxing happens strictly at the call boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallValAbi {
    Boxed,
    Int,
    Float,
    Bool,
}

impl CallValAbi {
    /// The unboxed scalar this ABI passes, if any.
    pub const fn scalar(self) -> Option<ScalarAbi> {
        match self {
            Self::Boxed => None,
            Self::Int => Some(ScalarAbi::Int),
            Self::Float => Some(ScalarAbi::Float),
            Self::Bool => Some(ScalarAbi::Bool),
        }
    }
}

/// The runtime `Value` header tag of a boxed scalar.
pub const fn scalar_tag(scalar: ScalarAbi) -> bex2_heap_types::TruncatedTypeTag {
    match scalar {
        ScalarAbi::Int => bex2_heap_types::TruncatedTypeTag::INT,
        ScalarAbi::Float => bex2_heap_types::TruncatedTypeTag::FLOAT,
        ScalarAbi::Bool => bex2_heap_types::TruncatedTypeTag::BOOL,
    }
}

/// Resolved metadata for a single compiled function.
#[derive(Debug, Clone)]
pub struct CompiledFuncSpec {
    pub id: CompiledFuncId,
    pub key: CompiledFuncKey,
    pub symbol_name: String,
    pub display_name: String,
    pub type_arity: usize,
    pub required_incoming_type_args: usize,
    pub body_required_type_args: u16,
    pub param_abis: Vec<CallValAbi>,
    pub ret_abi: CallValAbi,
    pub can_throw: bool,
    pub is_stdlib: bool,
    pub block_count: usize,
    pub stmt_count: usize,
}

impl CompiledFuncSpec {
    pub fn is_closure(&self) -> bool {
        matches!(self.key, CompiledFuncKey::Lambda { .. })
    }

    pub fn arity(&self) -> usize {
        self.param_abis.len()
    }

    /// Returns `true` if all parameters of this function fit in argument
    /// registers under Cranelift `CallConv::Tail` on both `AArch64` (`x2..x7`,
    /// `v0..v7`) and `x86_64` (`rdi/rsi/rdx/rcx/r8/r9`, `xmm0..xmm7`).
    ///
    /// When both caller and callee fit in registers (zero stack arguments),
    /// Cranelift keeps `incoming_args_size == tail_args_size == 0`, so
    /// `return_call` never adjusts `fp` or shifts `caller_sp`, preserving the
    /// `fp + 2 * WORD_SIZE == caller_sp` GC stack-walk invariant.
    pub fn fits_in_tail_call_regs(&self) -> bool {
        let mut int_slots = usize::from(self.is_closure()) + self.type_arity * 2;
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

    /// Look up the [`MirFunctionBody`] for this spec (always `Bytecode`).
    pub fn mir_body<'a>(&self, program: &'a LinkedMirProgram) -> &'a MirFunctionBody {
        bytecode_body(self.key.resolve(program))
    }
}

fn bytecode_body(func: &MirFunction) -> &MirFunctionBody {
    match &func.kind {
        MirFunctionKind::Bytecode(body) => body,
        MirFunctionKind::Builtin { .. } => {
            unreachable!("CompiledFuncSpec only wraps Bytecode MIR functions")
        }
    }
}

pub fn type_param_names(func: &MirFunction) -> &[String] {
    func.signature
        .as_ref()
        .map_or(&[][..], |s| s.type_param_names.as_slice())
}

/// A runtime hook a class or enum provides, in symbol declaration order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookKind {
    FromJson,
    ToJson,
    Eq,
    Hash,
    ToString,
    Cleanup,
}

impl HookKind {
    pub const ALL: [Self; 6] = [
        Self::FromJson,
        Self::ToJson,
        Self::Eq,
        Self::Hash,
        Self::ToString,
        Self::Cleanup,
    ];

    /// The hook's entry in its class's static method table.
    pub const fn method(self) -> &'static str {
        match self {
            Self::FromJson => bex2_abi::CLASS_HOOK_FROM_JSON,
            Self::ToJson => bex2_abi::CLASS_HOOK_TO_JSON,
            Self::Eq => bex2_abi::CLASS_HOOK_EQ,
            Self::Hash => bex2_abi::CLASS_HOOK_HASH,
            Self::ToString => bex2_abi::CLASS_HOOK_TO_STRING,
            Self::Cleanup => bex2_abi::CLASS_HOOK_CLEANUP,
        }
    }

    /// The hook's name in its adapter symbol.
    pub fn name(self) -> &'static str {
        &self.method()["$hook.".len()..]
    }
}

/// The hooks of one class or enum, indexed by [`HookKind`].
pub type Hooks<T> = [Option<T>; HookKind::ALL.len()];

/// Canonical deduplicated key for a static [`bex2_heap_types::TypeObject`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TypeKey {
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

macro_rules! named_types {
    ($($variant:ident = [$($ns:literal),*] $name:literal,)*) => {
        /// A `baml.*` declaration reach and lowering find by namespace and name.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum NamedType { $($variant),* }

        impl NamedType {
            const ALL: &[(Self, &[&str], &str)] = &[$((Self::$variant, &[$($ns),*], $name)),*];
        }
    };
}

named_types! {
    Plan = ["spawn"] "Plan",
    FutureState = ["future"] "State",
    CancelToken = ["spawn"] "CancelToken",
    TaskId = ["spawn"] "TaskId",
    OsThread = ["sys"] "OsThread",
    Semaphore = ["sync"] "Semaphore",
    Permit = ["sync"] "Permit",
    Channel = ["sync"] "Channel",
    ChannelClosed = ["sync"] "ChannelClosed",
    ChannelEmpty = ["sync"] "ChannelEmpty",
    Timeout = ["errors"] "Timeout",
    Compare = ["ops"] "Compare",
    Equals = ["ops"] "Equals",
    Hasher = ["hash"] "Hasher",
    Add = ["ops"] "Add",
    Subtract = ["ops"] "Subtract",
    Multiply = ["ops"] "Multiply",
    Divide = ["ops"] "Divide",
    Remainder = ["ops"] "Remainder",
    BitAnd = ["ops"] "BitAnd",
    BitOr = ["ops"] "BitOr",
    BitXor = ["ops"] "BitXor",
    ShiftLeft = ["ops"] "ShiftLeft",
    ShiftRight = ["ops"] "ShiftRight",
}

/// The `baml.ops` interfaces `DispatchBinaryOp` dispatches through, indexed by
/// `op_tag`, with the method each one calls.
pub const BINARY_OPS: [(NamedType, &str); 10] = [
    (NamedType::Add, "add"),
    (NamedType::Subtract, "sub"),
    (NamedType::Multiply, "mul"),
    (NamedType::Divide, "div"),
    (NamedType::Remainder, "rem"),
    (NamedType::BitAnd, "bit_and"),
    (NamedType::BitOr, "bit_or"),
    (NamedType::BitXor, "bit_xor"),
    (NamedType::ShiftLeft, "shl"),
    (NamedType::ShiftRight, "shr"),
];

/// `baml.hash.DefaultHasher` methods the structural hash helpers call.
pub const HASHER_FNS: [&str; 3] = ["new", "_write", "_finish"];
const HASHER_NEW: usize = 0;
const HASHER_FINISH: usize = 2;

const JSON_ERRORS: [WellKnownType; 3] = [
    WellKnownType::JsonParseError,
    WellKnownType::JsonDecodeError,
    WellKnownType::JsonSerializationError,
];

const WELL_KNOWN_COUNT: usize = WellKnownType::OrderingEnum as usize + 1;
// `WellKnownType` lists the `WellKnownClass`es first, with the same discriminants.
const _: () = assert!(WellKnownClass::COUNT == WellKnownType::OrderingEnum as usize);
const _: () = assert!(
    WellKnownClass::DefaultHasher.index() == WellKnownType::DefaultHasher as usize
        && WellKnownClass::OsThread.index() == WellKnownType::OsThread as usize
        && WellKnownClass::JsonParseError.index() == WellKnownType::JsonParseError as usize
);

/// Marks [`LangDecls`] as everything the linked program declares.
#[derive(Debug)]
pub enum Declared {}
/// Marks [`LangDecls`] as the declarations the reachable program uses.
#[derive(Debug)]
pub enum Reachable {}

/// The `baml.*` declarations reach seeds and lowering refers to by identity.
#[derive(Debug)]
pub struct LangDecls<S> {
    well_known: [Option<TypeDefId>; WELL_KNOWN_COUNT],
    named: [Option<TypeDefId>; NamedType::ALL.len()],
    hasher_fns: [Option<FuncId>; HASHER_FNS.len()],
    state: PhantomData<S>,
}

impl<S> LangDecls<S> {
    pub fn well_known(&self, wk: WellKnownType) -> Option<TypeDefId> {
        self.well_known[wk as usize]
    }

    pub fn class(&self, wk: WellKnownClass) -> Option<TypeDefId> {
        self.well_known[wk.index()]
    }

    pub fn named(&self, ty: NamedType) -> Option<TypeDefId> {
        self.named[ty as usize]
    }

    /// The `DefaultHasher` methods, in [`HASHER_FNS`] order.
    pub fn hasher_fns(&self) -> [Option<FuncId>; HASHER_FNS.len()] {
        self.hasher_fns
    }
}

impl LangDecls<Declared> {
    fn discover(program: &LinkedMirProgram) -> Self {
        let mut well_known = [None; WELL_KNOWN_COUNT];
        for &(wk, tid) in &program.well_known_types {
            well_known[wk as usize] = Some(tid);
        }
        let mut named = [None; NamedType::ALL.len()];
        for (tid, ns, name) in lang_type_defs(program, LangPackage::Baml) {
            if let Some(&(ty, ..)) = NamedType::ALL
                .iter()
                .find(|(_, n, m)| *n == ns && *m == name)
            {
                named[ty as usize] = Some(tid);
            }
        }
        let hasher = well_known[WellKnownType::DefaultHasher as usize];
        let mut hasher_fns = [None; HASHER_FNS.len()];
        for pkg in lang_packages(program, LangPackage::Baml) {
            for fid in pkg.func_range.clone().map(FuncId::new) {
                if let FuncKey::Method { class, name } = &program.func(fid).1.key
                    && Some(*class) == hasher
                    && let Some(i) = HASHER_FNS.iter().position(|m| *m == name.as_str())
                {
                    hasher_fns[i] = Some(fid);
                }
            }
        }
        Self {
            well_known,
            named,
            hasher_fns,
            state: PhantomData,
        }
    }

    fn reachable(
        self,
        types: &BTreeSet<TypeDefId>,
        fns: impl Fn(FuncId) -> bool,
    ) -> LangDecls<Reachable> {
        let seen = |t: Option<TypeDefId>| t.filter(|t| types.contains(t));
        LangDecls {
            well_known: self.well_known.map(seen),
            named: self.named.map(seen),
            hasher_fns: self.hasher_fns.map(|f| f.filter(|&f| fns(f))),
            state: PhantomData,
        }
    }
}

/// Builtin symbol name passed to `baml_rt_unimplemented_native_stdlib` for
/// unimplemented non-BEP-092 builtins (the runtime adds the prefix).
fn unimplemented_symbol(lf: &LocalFunc) -> &str {
    match &lf.body.kind {
        MirFunctionKind::Builtin {
            native_key__vm_only: Some(key),
            ..
        } => key,
        _ => "<unknown>",
    }
}

/// Async I/O stdlib crates that link `bex2_netpoll` / `bex2_blocking` / `bex2_async_io`
/// (and OS networking/crypto libs). Pure-compute binaries link none of these.
const ASYNC_IO_STD_CRATES: &[&str] = &["std_fs", "std_http", "std_net", "std_process", "std_ws"];

/// The crate name of a `rust function` or `rust class` that names none.
const DEFAULT_CRATE: &str = "default";

/// Top-level `reflect` classes whose methods the runtime implements.
const REFLECT_NATIVE_CLASSES: &[&str] = &[
    "Type",
    "Class",
    "GenericClass",
    "Enum",
    "EnumVariant",
    "Union",
    "Literal",
    "Array",
    "Map",
    "Interface",
    "GenericInterface",
    "Primitive",
    "Function",
    "Tuple",
    "TypeAlias",
];

/// Further `reflect` declarations the runtime constructs, by namespace.
const REFLECT_RUNTIME_TYPES: &[(&[&str], &[&str])] = &[
    (&[], REFLECT_NATIVE_CLASSES),
    (
        &[],
        &[
            "Meta",
            "Diagnostic",
            "AnyClass",
            "AnyFunction",
            "Package",
            "Arg",
            "Signature",
            "InvalidArgumentError",
        ],
    ),
    (&["class"], &["Field", "Kind"]),
    (&["enum"], &["Value"]),
    (&["function"], &["Parameter"]),
    (&["primitive"], &["Kind"]),
    (
        &["errors"],
        &[
            "InvalidArgument",
            "CompilationError",
            "NotFound",
            "TypeMismatch",
        ],
    ),
];

fn lang_packages(
    program: &LinkedMirProgram,
    lang: LangPackage,
) -> impl Iterator<Item = &baml_mir_linker::LinkedPackage> {
    program
        .packages
        .iter()
        .filter(move |p| p.kind == PackageKind::Language(lang))
}

/// Every type def of the language package `lang`, with its namespace and name.
fn lang_type_defs(
    program: &LinkedMirProgram,
    lang: LangPackage,
) -> impl Iterator<Item = (TypeDefId, Vec<&str>, &str)> {
    lang_packages(program, lang)
        .flat_map(|pkg| pkg.type_def_range.clone().map(TypeDefId::new))
        .map(move |tid| {
            let td = &program.type_def(tid).1;
            let ns = td.namespace.iter().map(baml_base::Name::as_str).collect();
            (tid, ns, td.name.as_str())
        })
}

/// Default BEP-092 crate name for a bare `rust` item in a package of `kind`,
/// when neither the item nor its enclosing `rust class` names a crate.
fn default_rust_crate(kind: PackageKind) -> Option<&'static str> {
    match kind {
        PackageKind::Ordinary => Some(DEFAULT_CRATE),
        PackageKind::Language(lang) => lang.default_rust_crate(),
    }
}

/// Effective `rust "<crate>"` name for a `rust function`, inheriting from an
/// enclosing `rust "<crate>" class` and falling back to [`default_rust_crate`]
/// when omitted.
fn effective_rust_crate<'a>(
    program: &'a LinkedMirProgram,
    kind: PackageKind,
    lf: &'a LocalFunc,
    rust_meta: &'a baml_bcu::RustFnMeta,
) -> Option<&'a str> {
    rust_meta
        .crate_name
        .as_deref()
        .or_else(|| {
            if let FuncKey::Method { class, .. } = &lf.key
                && let LocalTypeDecl::Class(cls) = &program.type_def(*class).1.decl
            {
                cls.rust.as_ref().and_then(|r| r.crate_name.as_deref())
            } else {
                None
            }
        })
        .or_else(|| default_rust_crate(kind))
}

/// How a builtin function dispatches in native AOT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bep092Dispatch<'a> {
    /// Handled by runtime intrinsics or unimplemented language-package builtins.
    NotBep092,
    /// Lowered directly by Cranelift as a native intrinsic (`reflect.call_any`).
    NativeIntrinsic,
    /// `reflect._render_cause`, lowered directly to resumable `baml_rt_value_to_string_start`.
    ReflectRenderCause,
    /// `log._emit`, lowered directly to resumable `baml_rt_log_emit_start`.
    LogEmit,
    /// BEP-092 C-ABI symbol exported directly by `bex2_runtime`.
    RuntimeBuiltin,
    /// BEP-092 C-ABI symbol exported by a separate `lib<crate>.a` archive.
    ExternalCrate(&'a str),
}

fn classify_builtin(
    program: &LinkedMirProgram,
    fid: FuncId,
    options: ReachOptions,
) -> Bep092Dispatch<'_> {
    let (pkg_idx, lf) = program.func(fid);
    let kind = program.package(*pkg_idx).kind;
    let is_reflect = kind == PackageKind::Language(LangPackage::Reflect);
    let is_trace = kind == PackageKind::Language(LangPackage::Trace);
    let is_ai_internal_sanitize = kind == PackageKind::Language(LangPackage::Ai)
        && matches!(&lf.key, FuncKey::Free(ln)
            if ln.namespace().len() == 1
                && ln.namespace()[0].as_str() == "internal"
                && matches!(ln.name().as_str(), "_sanitize_text" | "_sanitize_request_header"));
    let is_ast = kind == PackageKind::Language(LangPackage::Ast);
    let reflect_free = |names: &[&str]| {
        is_reflect
            && matches!(&lf.key, FuncKey::Free(ln)
                if ln.namespace().is_empty() && names.contains(&ln.name().as_str()))
    };
    let is_log = kind == PackageKind::Language(LangPackage::Log);
    let log_free = |names: &[&str]| {
        is_log
            && matches!(&lf.key, FuncKey::Free(ln)
                if ln.namespace().is_empty() && names.contains(&ln.name().as_str()))
    };
    let MirFunctionKind::Builtin { rust, .. } = &lf.body.kind else {
        unreachable!("only builtins dispatch natively")
    };
    let crate_name = rust
        .as_ref()
        .map(|meta| effective_rust_crate(program, kind, lf, meta));
    match (kind, crate_name) {
        _ if reflect_free(&["call_any"]) && crate_name.flatten().is_none() => {
            Bep092Dispatch::NativeIntrinsic
        }
        _ if reflect_free(&["_render_cause"]) && crate_name.flatten().is_none() => {
            Bep092Dispatch::ReflectRenderCause
        }
        _ if log_free(&["_emit"]) && crate_name.flatten().is_none() => Bep092Dispatch::LogEmit,
        (_, None) | (PackageKind::Language(_), Some(Some("baml_runtime"))) => {
            Bep092Dispatch::NotBep092
        }
        (_, Some(Some(name))) => Bep092Dispatch::ExternalCrate(name),
        _ if is_trace || is_ast || is_ai_internal_sanitize => Bep092Dispatch::RuntimeBuiltin,
        _ if reflect_free(&["signature"]) => Bep092Dispatch::RuntimeBuiltin,
        _ if is_reflect
            && matches!(&lf.key, FuncKey::Method { class, name } if {
                let td = &program.type_def(*class).1;
                (td.namespace.is_empty()
                    && !matches!(
                        (td.name.as_str(), name.as_str()),
                        ("Class", "_new" | "_extends" | "builder")
                            | ("Enum", "new")
                            | ("Interface", "implementation")
                            | ("Package", "_with_types")
                    )
                    && (REFLECT_NATIVE_CLASSES.contains(&td.name.as_str())
                        || td.name.as_str() == "Signature"
                        || (td.name.as_str() == "Package"
                            && (options.runtime_compile_natives
                                || !matches!(name.as_str(), "_compile" | "_finish" | "_macro_step")))))
                    || (td.namespace.len() == 1
                        && ((td.namespace[0].as_str() == "class" && td.name.as_str() == "Field")
                            || (td.namespace[0].as_str() == "enum" && td.name.as_str() == "Value")))
            }) =>
        {
            Bep092Dispatch::RuntimeBuiltin
        }
        _ => Bep092Dispatch::NotBep092,
    }
}

/// Resolved metadata for a reachable BEP-092 `rust function`.
#[derive(Debug, Clone)]
pub struct Bep092RustFnSpec {
    pub fid: FuncId,
    pub symbol_name: String,
    pub abi: RustCallAbi,
}

/// How a call to a reachable builtin function lowers.
#[derive(Debug)]
pub enum BuiltinCallee {
    /// `reflect.call_any`, lowered natively by `lower_reflect_call_any`.
    NativeIntrinsic,
    /// `reflect._render_cause`, lowered natively to resumable `baml_rt_value_to_string_start`.
    ReflectRenderCause,
    /// `log._emit`, lowered natively to resumable `baml_rt_log_emit_start`.
    LogEmit,
    /// A BEP-092 `rust function` with a C symbol.
    Rust(Bep092RustFnSpec),
    /// A BEP-092 `rust function` whose key has no C symbol (an impl or
    /// interface default method); calls are a typed compile error (`NB-71`).
    UnmappedRust,
    /// Not implemented natively: calls raise through
    /// `baml_rt_unimplemented_native_stdlib` with this symbol.
    Unimplemented(String),
}

/// A sorted, deduplicated table with a position lookup.
#[derive(Debug)]
pub struct Interned<T> {
    items: Vec<T>,
    positions: FxHashMap<T, usize>,
}

impl<T: Clone + Eq + Hash> Interned<T> {
    fn new(set: BTreeSet<T>) -> Self {
        let items: Vec<T> = set.into_iter().collect();
        let positions = items.iter().cloned().zip(0..).collect();
        Self { items, positions }
    }

    /// The position of `key`, which reach registered for whatever asks for it.
    pub fn index<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> usize
    where
        T: Borrow<Q>,
    {
        self.positions[key]
    }

    pub fn get<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<usize>
    where
        T: Borrow<Q>,
    {
        self.positions.get(key).copied()
    }
}

impl<T> Deref for Interned<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.items
    }
}

/// Complete deterministic reachability result consumed by `.rodata` emission,
/// trampoline generation, and parallel Cranelift codegen.
#[derive(Debug)]
pub struct ReachableSet {
    /// All reachable bytecode functions (top-level + flattened lambdas), sorted
    /// deterministically by [`CompiledFuncKey`].
    pub funcs: Vec<CompiledFuncSpec>,
    /// Every reachable builtin function, by `FuncId`.
    pub builtins: BTreeMap<FuncId, BuiltinCallee>,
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
    /// The reachable `baml.*` declarations lowering refers to by identity.
    pub lang: LangDecls<Reachable>,
    /// Sorted set of stdlib BEP-092 `rust "<crate>"` crate names referenced by
    /// reachable stdlib `rust function`s.
    pub needed_rust_crates: BTreeSet<String>,
    /// Sorted list of all reachable BEP-092 `rust "<crate>"` targets (stdlib and user).
    pub needed_rust_crate_targets: Vec<crate::NeededRustCrate>,
    /// Compiled runtime hooks per reachable class or enum.
    pub class_hooks: FxHashMap<TypeDefId, Hooks<CompiledFuncId>>,
    /// Indices into `program.impl_rules` per reachable interface.
    pub interface_rules: BTreeMap<TypeDefId, BTreeSet<usize>>,

    /// Package `$init` functions to run in exact `program.init_order`.
    pub init_funcs: Vec<FuncId>,

    /// Static string literals (`SmallStringObject` in `.rodata` for `<= 29`
    /// bytes, `StringObject` via `StaticProgramMetadata::strings` otherwise).
    pub strings: Interned<String>,
    /// Raw byte blobs in `.rodata` (runtime panic messages and
    /// `Rvalue::Uint8Array` literals).
    pub raw_bytes: Interned<Vec<u8>>,
    /// Static [`bex2_heap_types::TypeObject`] keys.
    pub static_types: Interned<TypeKey>,
}

impl ReachableSet {
    fn func_id(&self, key: &CompiledFuncKey) -> Option<CompiledFuncId> {
        self.funcs
            .binary_search_by(|spec| spec.key.cmp(key))
            .ok()
            .map(CompiledFuncId::new)
    }

    /// What a value that refers to `fid` points to. For anything but a Rust
    /// function, direct calls go there too.
    pub fn compiled_func_id(&self, fid: FuncId) -> Option<CompiledFuncId> {
        self.func_id(&CompiledFuncKey::TopLevel(fid))
            .or_else(|| self.func_id(&CompiledFuncKey::RustValue(fid)))
    }

    pub fn lambda_func_id(&self, root: FuncId, path: &[usize]) -> Option<CompiledFuncId> {
        self.func_id(&CompiledFuncKey::Lambda {
            root,
            path: path.to_vec(),
        })
    }

    /// Reachable BEP-092 `rust function`s with a C symbol, by `FuncId`.
    pub fn rust_fns(&self) -> impl Iterator<Item = &Bep092RustFnSpec> {
        self.builtins.values().filter_map(|b| match b {
            BuiltinCallee::Rust(spec) => Some(spec),
            _ => None,
        })
    }

    /// `true` iff any reachable stdlib `rust "<crate>"` function requires an async I/O stdlib crate.
    pub fn needs_io_runtime(&self) -> bool {
        self.needed_rust_crates
            .iter()
            .any(|c| ASYNC_IO_STD_CRATES.contains(&c.as_str()))
    }

    /// Builds a dense `FuncId`-indexed mask (`len == total_funcs`) marking every
    /// top-level function referenced anywhere in this reachable closure (compiled
    /// bytecode functions, lambda roots, Rust value wrappers, builtins, `$init`
    /// functions, raw function values, and structural hasher helpers).
    pub fn active_func_mask(&self, total_funcs: usize) -> Vec<bool> {
        let mut mask = vec![false; total_funcs];
        let mut mark = |fid: FuncId| {
            let idx = fid.as_usize();
            if idx < mask.len() {
                mask[idx] = true;
            }
        };
        for spec in &self.funcs {
            match &spec.key {
                CompiledFuncKey::TopLevel(fid)
                | CompiledFuncKey::Lambda { root: fid, .. }
                | CompiledFuncKey::RustValue(fid) => mark(*fid),
            }
        }
        for &fid in self.builtins.keys() {
            mark(fid);
        }
        for &fid in &self.init_funcs {
            mark(fid);
        }
        for &fid in &self.raw_func_values {
            mark(fid);
        }
        for fid in self.lang.hasher_fns.into_iter().flatten() {
            mark(fid);
        }
        mask
    }
}

/// Options controlling [`analyze_with`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReachOptions {
    /// Keep every impl rule declared by packages in `program.init_order`,
    /// regardless of whether the target type or interface was referenced inside
    /// the new package (required for dynamically loaded packages).
    pub open_world: bool,
    /// Resolve `reflect.Package._compile` and `reflect.Package._finish` to
    /// runtime builtins instead of unimplemented stubs.
    pub runtime_compile_natives: bool,
}

/// Linker symbol name of `reflect.Package._compile`.
pub const COMPILE_NATIVE_SYMBOL: &str = "__baml_rust_M_7_reflect_0_7_Package_9__ucompile";

/// The closure of `program` that has to be in the binary for `roots`, whichever
/// back end builds it. The machine code and the Rust crates that are linked to it
/// both come from this one result, so that neither refers to what the other left
/// out.
///
/// A program that reaches `reflect.Package.compile` also keeps what only the code
/// that it compiles later can use: the language packages, and every method and
/// interface implementation of the packages that code can depend on.
pub fn analyze_program(program: &LinkedMirProgram, roots: &CompileRoots) -> ReachableSet {
    let reach = analyze_closed(program, roots);
    if !reach.has_runtime_compile() {
        return reach;
    }
    analyze_with(
        program,
        &seed_language_roots(program, roots),
        ReachOptions {
            open_world: true,
            runtime_compile_natives: true,
        },
    )
}

/// The closure of `program` from `roots`, without what only code that it compiles
/// at run time can use.
pub fn analyze_closed(program: &LinkedMirProgram, roots: &CompileRoots) -> ReachableSet {
    analyze_with(
        program,
        roots,
        ReachOptions {
            open_world: false,
            runtime_compile_natives: true,
        },
    )
}

impl ReachableSet {
    /// Whether this reachable set includes `reflect.Package._compile`.
    pub fn has_runtime_compile(&self) -> bool {
        self.rust_fns()
            .any(|f| f.symbol_name == COMPILE_NATIVE_SYMBOL)
    }

    /// The user and dependency packages whose Rust the binary needs.
    pub fn user_rust_packages(&self) -> impl Iterator<Item = PackageIdx> {
        self.needed_rust_crate_targets
            .iter()
            .filter(|target| !target.is_stdlib)
            .map(|target| target.package)
    }
}

/// Extends `roots` with all functions, nominal types, and globals declared in
/// every built-in language package (`PackageKind::Language(_)`) so a static
/// binary that reaches `reflect.Package.compile` exposes live stdlib objects
/// (`PackageObject`, `ClassObject`, `RawFunctionObject`, etc.) to grafted
/// scions without re-compiling stdlib at runtime.
fn seed_language_roots(program: &LinkedMirProgram, roots: &CompileRoots) -> CompileRoots {
    let mut r = roots.clone();
    for pkg in &program.packages {
        if matches!(pkg.kind, PackageKind::Language(_)) {
            for raw in pkg.func_range.clone() {
                let fid = FuncId::new(raw);
                if !r.funcs.contains(&fid) {
                    r.funcs.push(fid);
                }
            }
            for raw in pkg.type_def_range.clone() {
                let tid = TypeDefId::new(raw);
                if !r.types.contains(&tid) {
                    r.types.push(tid);
                }
            }
            for raw in pkg.global_range.clone() {
                let gid = GlobalId::new(raw);
                if !r.globals.contains(&gid) {
                    r.globals.push(gid);
                }
            }
        }
    }
    r
}

/// Computes the deterministic reachable closure of `program` from `roots`.
pub fn analyze(program: &LinkedMirProgram, roots: &CompileRoots) -> ReachableSet {
    analyze_with(program, roots, ReachOptions::default())
}

/// Computes the deterministic reachable closure of `program` from `roots`
/// using explicit [`ReachOptions`].
pub fn analyze_with(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    options: ReachOptions,
) -> ReachableSet {
    let impl_rule_index = ImplRuleIndex::new(&program.impl_rules);
    let mut state = ReachState::new(program, options, &impl_rule_index);

    // Always include `Unknown` so structural fallback rules and untyped containers have a descriptor.
    state.register_type_key(&TypeKey::Unknown);

    // Unconditionally enqueue all 19 core panic, error, and catch-context classes
    // whenever `LangPackage::Baml` is present in the linked program.
    for &wk in WellKnownClass::CORE_PANIC_AND_ERROR {
        state.enqueue_types(state.lang.class(wk));
    }

    // 1. Seed from explicit compile roots.
    for &fid in &roots.funcs {
        state.func_value(fid);
    }
    state.enqueue_types(roots.types.iter().copied());
    for &gid in &roots.globals {
        state.globals.push(gid);
    }

    // 2. Seed all `$init` functions in `program.init_order`.
    let mut init_funcs = Vec::new();
    for &pkg_idx in &program.init_order {
        if let Some(init_fn) = program.package(pkg_idx).init_func {
            init_funcs.push(init_fn);
            state.enqueue_func(init_fn);
        }
    }

    // 2b. In open-world mode (dynamically loaded packages), seed every impl
    //     rule owned by packages in `program.init_order` so rules targeting
    //     host classes, local interfaces, or primitive/blanket types are always
    //     materialized and attached to their target interfaces, and seed
    //     default methods of local interfaces so virtual dispatch through an
    //     inherited default method never encounters a missing slot.
    if options.open_world {
        let init_pkgs: FxHashSet<PackageIdx> = program.init_order.iter().copied().collect();
        for &pkg_idx in &program.init_order {
            for &rule_idx in impl_rule_index.for_package(pkg_idx) {
                let (_, rule) = &program.impl_rules[rule_idx];
                state.types.push(rule.interface);
                state.visit_impl_rule(rule.interface, rule_idx);
                let (iface_pkg, td) = program.type_def(rule.interface);
                if init_pkgs.contains(iface_pkg)
                    && let LocalTypeDecl::Interface(iface) = &td.decl
                {
                    for m in &iface.methods {
                        if let Some(fid) = iface.method_default(m) {
                            state.enqueue_func(fid);
                            state.mark_needs_trampoline_top(fid);
                        }
                        if let Some(fid) = iface.default_impl_method(m) {
                            state.enqueue_func(fid);
                            state.mark_needs_trampoline_top(fid);
                        }
                    }
                }
            }
        }
        for &pkg_idx in &program.init_order {
            let pkg = program.package(pkg_idx);
            for raw_tid in pkg.type_def_range.clone() {
                let tid = TypeDefId::new(raw_tid);
                if let LocalTypeDecl::Interface(iface) = &program.type_def(tid).1.decl {
                    for m in &iface.methods {
                        if let Some(fid) = iface.method_default(m) {
                            state.enqueue_func(fid);
                            state.mark_needs_trampoline_top(fid);
                        }
                        if let Some(fid) = iface.default_impl_method(m) {
                            state.enqueue_func(fid);
                            state.mark_needs_trampoline_top(fid);
                        }
                    }
                }
            }
        }
    }

    // 3. Fixed-point reachability traversal.
    state.run_worklist();

    // 3b. If any package had its exports seeded for reflection (`reflect.Package.root()`
    //     or `reflect.Package.current()`), include its `test_init` (if any) in `init_funcs`
    //     so `$tests` globals are populated before `testing.registry()` / `Package.globals()`.
    for &pkg_idx in &program.init_order {
        if state.seeded_packages.contains(&pkg_idx)
            && let Some(test_init) = program.package(pkg_idx).test_init
            && !init_funcs.contains(&test_init)
        {
            init_funcs.push(test_init);
            state.enqueue_func(test_init);
        }
    }
    state.run_worklist();

    // 4. Finalize deterministic sorted tables.
    state.finish(init_funcs)
}

/// Compact binary encoding of a [`baml_type::CallLayout`] stored in `.rodata`
/// for runtime `baml_rt_call_value_prepare` argument remapping:
/// `[u32 count LE][for each slot: 0u8 (None) | 1u8 + u32 len LE + UTF-8 bytes]`.
pub fn encode_call_layout(layout: &baml_type::CallLayout) -> Vec<u8> {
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

/// Converts a [`TyTemplate`] into its canonical [`TypeKey`].
pub fn template_to_type_key(ty: &TyTemplate) -> TypeKey {
    let rec = template_to_type_key;
    let entries = |entries: &[(baml_base::Name, TyTemplate)]| {
        entries
            .iter()
            .map(|(n, t)| (n.as_str().to_owned(), rec(t)))
            .collect()
    };
    match ty {
        TyTemplate::Null => TypeKey::Null,
        TyTemplate::Bool => TypeKey::Bool,
        TyTemplate::Int => TypeKey::Int,
        TyTemplate::Float => TypeKey::Float,
        TyTemplate::String => TypeKey::String,
        TyTemplate::Uint8Array => TypeKey::Bytes,
        TyTemplate::Bigint => TypeKey::Bigint,
        TyTemplate::Class(id, args) => TypeKey::Class(*id, args.iter().map(rec).collect()),
        TyTemplate::Enum(id) => TypeKey::Enum(*id),
        TyTemplate::EnumVariant(id, variant) => {
            TypeKey::EnumVariant(*id, variant.as_str().to_owned())
        }
        TyTemplate::Interface(id, args, assoc) => {
            TypeKey::Interface(*id, args.iter().map(rec).collect(), entries(assoc))
        }
        TyTemplate::List(inner) => TypeKey::Array(Box::new(rec(inner))),
        TyTemplate::Map { key, value } => TypeKey::Map(Box::new(rec(key)), Box::new(rec(value))),
        TyTemplate::Tuple(elems) => TypeKey::Tuple(elems.iter().map(rec).collect()),
        TyTemplate::Union(members) => normalize_union_keys(members.iter().map(rec).collect()),
        TyTemplate::Literal(lit, _) => match lit {
            Literal::Int(n) => TypeKey::LiteralInt(*n),
            Literal::Bool(b) => TypeKey::LiteralBool(*b),
            Literal::String(s) => TypeKey::LiteralString(s.clone()),
            Literal::Float(s) => {
                TypeKey::LiteralFloat(s.parse::<f64>().unwrap_or(f64::NAN).to_bits())
            }
            Literal::Bigint(s) => TypeKey::LiteralBigint(s.to_string()),
        },
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => TypeKey::Function(
            params
                .iter()
                .map(|p| {
                    let name = p.name.as_ref().map(|n| n.as_str().to_owned());
                    (name, rec(&p.ty), p.mode)
                })
                .collect(),
            Box::new(rec(ret)),
            Box::new(rec(throws)),
        ),
        TyTemplate::Future(ok, err) => TypeKey::Future(Box::new(rec(ok)), Box::new(rec(err))),
        TyTemplate::Never => TypeKey::Never,
        TyTemplate::Type => TypeKey::Type,
        TyTemplate::TypeAlias(id) => TypeKey::TypeAlias(*id),
        TyTemplate::TypeArgRef(slot) => TypeKey::TypeArgRef(*slot),
        TyTemplate::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => TypeKey::AssociatedTypeProjection {
            base: Box::new(rec(base)),
            iface: interface.name,
            iface_args: interface.generics.iter().map(rec).collect(),
            iface_assoc: entries(&interface.associated_types),
            member: member.as_str().to_owned(),
        },
        TyTemplate::Resource => TypeKey::Resource,
        TyTemplate::PromptAst => TypeKey::PromptAst,
        TyTemplate::Unknown => TypeKey::Unknown,
    }
}

/// Converts a [`RuntimeTy`] into its canonical [`TypeKey`]; type variables
/// become `Unknown`.
pub fn runtime_ty_to_type_key(ty: &RuntimeTy) -> TypeKey {
    template_to_type_key(&runtime_to_template(ty, &|_| None))
}

/// Converts a type in an interface declaration into its canonical
/// [`TypeKey`], with the interface's slots as type-argument references:
/// its type arguments, then its associated types, then `Self`.
pub fn interface_req_ty_to_type_key(
    iface_id: TypeDefId,
    iface: &LocalInterfaceDecl,
    ty: &RuntimeTy,
) -> TypeKey {
    let slot =
        |slot: usize| TyTemplate::TypeArgRef(u32::try_from(slot).expect("interface slot fits u32"));
    let template = runtime_to_template(ty, &|leaf| match leaf {
        RuntimeTy::TypeVar(param) if param.as_str() == "Self" => {
            Some(slot(iface.args.len() + iface.assoc.len()))
        }
        RuntimeTy::TypeVar(param) => iface
            .args
            .iter()
            .position(|(name, _)| name.as_str() == param.as_str())
            .map(slot),
        RuntimeTy::AssociatedTypeProjection {
            base,
            interface,
            member,
        } if matches!(base.as_ref(), RuntimeTy::TypeVar(p) if p.as_str() == "Self")
            && interface.name == iface_id =>
        {
            let assoc_idx = iface.assoc.iter().position(|(n, _)| n == member)?;
            Some(slot(iface.args.len() + assoc_idx))
        }
        _ => None,
    });
    template_to_type_key(&template)
}

/// Converts a [`RuntimeTy`] into a [`TyTemplate`]. `leaf` decides each type
/// variable and associated-type projection; where it returns `None`, a type
/// variable becomes `Unknown` and a projection stays structural.
fn runtime_to_template(
    ty: &RuntimeTy,
    leaf: &impl Fn(&RuntimeTy) -> Option<TyTemplate>,
) -> TyTemplate {
    if matches!(
        ty,
        RuntimeTy::TypeVar(_) | RuntimeTy::AssociatedTypeProjection { .. }
    ) && let Some(template) = leaf(ty)
    {
        return template;
    }
    let rec = |t: &RuntimeTy| runtime_to_template(t, leaf);
    let entries = |entries: &[(baml_base::Name, RuntimeTy)]| {
        entries.iter().map(|(n, t)| (n.clone(), rec(t))).collect()
    };
    match ty {
        RuntimeTy::Null => TyTemplate::Null,
        RuntimeTy::Bool => TyTemplate::Bool,
        RuntimeTy::Int => TyTemplate::Int,
        RuntimeTy::Float => TyTemplate::Float,
        RuntimeTy::String => TyTemplate::String,
        RuntimeTy::Uint8Array => TyTemplate::Uint8Array,
        RuntimeTy::Bigint => TyTemplate::Bigint,
        RuntimeTy::Literal(lit, freshness) => TyTemplate::Literal(lit.clone(), *freshness),
        RuntimeTy::Class(id, args) => TyTemplate::Class(*id, args.iter().map(rec).collect()),
        RuntimeTy::Enum(id) => TyTemplate::Enum(*id),
        RuntimeTy::EnumVariant(id, v) => TyTemplate::EnumVariant(*id, v.clone()),
        RuntimeTy::Interface(id, args, assoc) => {
            TyTemplate::Interface(*id, args.iter().map(rec).collect(), entries(assoc))
        }
        RuntimeTy::List(inner) => TyTemplate::List(Box::new(rec(inner))),
        RuntimeTy::Map { key, value } => TyTemplate::Map {
            key: Box::new(rec(key)),
            value: Box::new(rec(value)),
        },
        RuntimeTy::Tuple(elems) => TyTemplate::Tuple(elems.iter().map(rec).collect()),
        RuntimeTy::Union(members) => TyTemplate::Union(members.iter().map(rec).collect()),
        RuntimeTy::Function {
            params,
            ret,
            throws,
        } => TyTemplate::Function {
            params: params
                .iter()
                .map(|p| baml_type::TyTemplateFunctionParamTy {
                    name: p.name.clone(),
                    ty: rec(&p.ty),
                    mode: p.mode,
                })
                .collect(),
            ret: Box::new(rec(ret)),
            throws: Box::new(rec(throws)),
        },
        RuntimeTy::Future(ok, err) => TyTemplate::Future(Box::new(rec(ok)), Box::new(rec(err))),
        RuntimeTy::TypeAlias(id) => TyTemplate::TypeAlias(*id),
        RuntimeTy::Type => TyTemplate::Type,
        RuntimeTy::Resource => TyTemplate::Resource,
        RuntimeTy::PromptAst => TyTemplate::PromptAst,
        RuntimeTy::Never => TyTemplate::Never,
        RuntimeTy::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => TyTemplate::AssociatedTypeProjection {
            base: Box::new(rec(base)),
            interface: Box::new(TyTemplateInterface {
                name: interface.name,
                generics: interface.generics.iter().map(rec).collect(),
                associated_types: entries(&interface.associated_types),
            }),
            member: member.clone(),
        },
        RuntimeTy::TypeVar(_) | RuntimeTy::Unknown => TyTemplate::Unknown,
    }
}

/// Returns the list element [`TyTemplate`] for a statement assignment destination
/// when the destination is a local or captured cell typed as `T[]`.
///
/// Explicitly ignores `Place::Field` because class field declarations carry
/// unsubstituted class `TypeVar`s that do not live in the enclosing function's
/// `type_param_names`. Shared by reachability and lowering
/// (`eval_dest_list_elem_type_val`) so both always agree.
pub fn dest_list_elem_template(
    body: &MirFunctionBody,
    destination: &Place,
    type_param_names: &[String],
) -> Option<TyTemplate> {
    let local_ty = match destination {
        Place::Local(l) | Place::Deref(CellId::Local(l)) => body.locals.get(l.0).map(|ld| &ld.ty),
        Place::Deref(CellId::Capture(idx)) => body.captures.get(*idx).and_then(Option::as_ref),
        _ => None,
    }?;
    let RuntimeTy::List(elem) = local_ty else {
        return None;
    };
    Some(runtime_to_template(elem, &|leaf| match leaf {
        RuntimeTy::TypeVar(p) if !p.is_scoped() => Some(
            type_param_names
                .iter()
                .position(|n| n.as_str() == p.name().as_str())
                .and_then(|idx| u32::try_from(idx).ok())
                .map_or(TyTemplate::Unknown, TyTemplate::TypeArgRef),
        ),
        _ => Some(TyTemplate::Unknown),
    }))
}

/// The list element templates of `body`'s array-building assignments, which
/// lowering reads from their destinations.
fn array_dest_elems<'b>(
    body: &'b MirFunctionBody,
    type_param_names: &'b [String],
) -> impl Iterator<Item = TyTemplate> + 'b {
    body.blocks
        .iter()
        .flat_map(|bb| &bb.statements)
        .filter_map(move |stmt| match &stmt.kind {
            StatementKind::Assign {
                destination,
                value:
                    Rvalue::Aggregate {
                        kind: AggregateKind::Array,
                        ..
                    }
                    | Rvalue::Heap {
                        op: InlineHeapOp::Alloc(AllocHeapOp::ArrayFilled),
                        ..
                    },
            } => dest_list_elem_template(body, destination, type_param_names),
            _ => None,
        })
}

/// Canonicalizes union members: nested unions and optionals are flattened in
/// first-occurrence order, `Null` moves last, and a single member with `Null`
/// becomes `Optional`.
fn normalize_union_keys(members: Vec<TypeKey>) -> TypeKey {
    fn flatten(member: TypeKey, has_null: &mut bool, out: &mut Vec<TypeKey>) {
        match member {
            TypeKey::Null => *has_null = true,
            TypeKey::Optional(inner) => {
                *has_null = true;
                flatten(*inner, has_null, out);
            }
            TypeKey::Union(sub) => sub.into_iter().for_each(|s| flatten(s, has_null, out)),
            other if !out.contains(&other) => out.push(other),
            _ => {}
        }
    }
    let mut has_null = false;
    let mut members_out = Vec::with_capacity(members.len());
    for m in members {
        flatten(m, &mut has_null, &mut members_out);
    }
    match (has_null, members_out.len()) {
        (true, 0) => TypeKey::Null,
        (true, 1) => TypeKey::Optional(Box::new(members_out.remove(0))),
        (false, 0) => TypeKey::Never,
        (false, 1) => members_out.remove(0),
        (true, _) => {
            members_out.push(TypeKey::Null);
            TypeKey::Union(members_out)
        }
        (false, _) => TypeKey::Union(members_out),
    }
}

/// Built-in `baml` interfaces whose explicit class/enum overrides are cached
/// as fast-path runtime hooks (`ClassObject::$hook.*`) and checked by WASM
/// codec tree-shaking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinHookInterface {
    FromJson,
    ToJson,
    Equals,
    ToString,
}

impl BuiltinHookInterface {
    pub const fn hook_methods(self) -> &'static [&'static str] {
        match self {
            Self::FromJson => &["from_json"],
            Self::ToJson => &["to_json"],
            Self::Equals => &["eq", "hash"],
            Self::ToString => &["to_string"],
        }
    }
}

/// Identifies whether `iface_id` is one of the built-in runtime hook interfaces
/// (`baml.FromJson`, `baml.ToJson`, `baml.ops.Equals`, `baml.ToString`).
pub fn builtin_hook_interface(
    program: &LinkedMirProgram,
    iface_id: TypeDefId,
) -> Option<BuiltinHookInterface> {
    let (pkg_idx, td) = program.type_def(iface_id);
    if !matches!(td.decl, LocalTypeDecl::Interface(_)) {
        return None;
    }
    if program.package(*pkg_idx).kind != PackageKind::Language(LangPackage::Baml) {
        return None;
    }
    match (td.namespace.as_slice(), td.name.as_str()) {
        ([], "FromJson") => Some(BuiltinHookInterface::FromJson),
        ([], "ToJson") => Some(BuiltinHookInterface::ToJson),
        ([], "ToString") => Some(BuiltinHookInterface::ToString),
        ([ns], "Equals") if ns.as_str() == "ops" => Some(BuiltinHookInterface::Equals),
        _ => None,
    }
}

/// A deduplicating work queue: an item is queued the first time it is pushed.
struct Worklist<T> {
    seen: BTreeSet<T>,
    queue: VecDeque<T>,
}

impl<T> Default for Worklist<T> {
    fn default() -> Self {
        Self {
            seen: BTreeSet::new(),
            queue: VecDeque::new(),
        }
    }
}

impl<T: Ord + Clone> Worklist<T> {
    fn push(&mut self, item: T) {
        if self.seen.insert(item.clone()) {
            self.queue.push_back(item);
        }
    }

    fn pop(&mut self) -> Option<T> {
        self.queue.pop_front()
    }
}

/// O(1) lookup index over `LinkedMirProgram::impl_rules`, avoiding O(T * R)
/// linear rescans across every visited type, interface, and package.
struct ImplRuleIndex {
    interfaces: FxHashMap<TypeDefId, Vec<usize>>,
    implementors: FxHashMap<TypeDefId, Vec<usize>>,
    packages: FxHashMap<PackageIdx, Vec<usize>>,
}

impl ImplRuleIndex {
    fn new(impl_rules: &[(PackageIdx, baml_bcu::mir::ImplRule)]) -> Self {
        let mut interfaces: FxHashMap<TypeDefId, Vec<usize>> = FxHashMap::default();
        let mut implementors: FxHashMap<TypeDefId, Vec<usize>> = FxHashMap::default();
        let mut packages: FxHashMap<PackageIdx, Vec<usize>> = FxHashMap::default();
        for (idx, (owner, rule)) in impl_rules.iter().enumerate() {
            interfaces.entry(rule.interface).or_default().push(idx);
            if let TyTemplate::Class(cid, _) | TyTemplate::Enum(cid) = &rule.for_ty_pattern {
                implementors.entry(*cid).or_default().push(idx);
            }
            packages.entry(*owner).or_default().push(idx);
        }
        Self {
            interfaces,
            implementors,
            packages,
        }
    }

    fn for_interface(&self, iface: TypeDefId) -> &[usize] {
        self.interfaces.get(&iface).map_or(&[], Vec::as_slice)
    }

    fn for_implementor(&self, tid: TypeDefId) -> &[usize] {
        self.implementors.get(&tid).map_or(&[], Vec::as_slice)
    }

    fn for_package(&self, pkg: PackageIdx) -> &[usize] {
        self.packages.get(&pkg).map_or(&[], Vec::as_slice)
    }
}

#[allow(clippy::struct_excessive_bools)]
struct ReachState<'a> {
    program: &'a LinkedMirProgram,
    options: ReachOptions,
    impl_rules: &'a ImplRuleIndex,
    lang: LangDecls<Declared>,
    funcs: Worklist<CompiledFuncKey>,
    types: Worklist<TypeDefId>,
    globals: Worklist<GlobalId>,
    builtins: BTreeMap<FuncId, BuiltinCallee>,
    needs_native_async: bool,
    seeded_panics: bool,
    seeded_reflect_types: bool,
    seeded_trace_types: bool,
    seeded_packages: FxHashSet<PackageIdx>,
    /// Code can be compiled at run time, and can use the macros of the packages
    /// in `seeded_packages`.
    seeds_macros: bool,
    needed_rust_crates: BTreeSet<String>,
    needed_rust_crate_targets: BTreeSet<crate::NeededRustCrate>,
    seeded_rust_crates: FxHashSet<(PackageIdx, &'a str)>,
    trampoline_keys: BTreeSet<CompiledFuncKey>,
    raw_func_values: BTreeSet<FuncId>,
    strings: BTreeSet<String>,
    raw_bytes: BTreeSet<Vec<u8>>,
    static_types: BTreeSet<TypeKey>,
    class_hooks: FxHashMap<TypeDefId, Hooks<FuncId>>,
    interface_rules: BTreeMap<TypeDefId, BTreeSet<usize>>,
    called_iface_methods: FxHashSet<(TypeDefId, String)>,
}

impl<'a> ReachState<'a> {
    fn new(
        program: &'a LinkedMirProgram,
        options: ReachOptions,
        impl_rules: &'a ImplRuleIndex,
    ) -> Self {
        Self {
            program,
            options,
            impl_rules,
            lang: LangDecls::discover(program),
            funcs: Worklist::default(),
            types: Worklist::default(),
            globals: Worklist::default(),
            builtins: BTreeMap::new(),
            needs_native_async: false,
            seeded_panics: false,
            seeded_reflect_types: false,
            seeded_trace_types: false,
            seeded_packages: FxHashSet::default(),
            seeds_macros: false,
            needed_rust_crates: BTreeSet::new(),
            needed_rust_crate_targets: BTreeSet::new(),
            seeded_rust_crates: FxHashSet::default(),
            trampoline_keys: BTreeSet::new(),
            raw_func_values: BTreeSet::new(),
            strings: BTreeSet::new(),
            raw_bytes: BTreeSet::new(),
            static_types: BTreeSet::new(),
            class_hooks: FxHashMap::default(),
            interface_rules: BTreeMap::new(),
            called_iface_methods: FxHashSet::default(),
        }
    }

    fn enqueue_func(&mut self, fid: FuncId) {
        let program = self.program;
        let (pkg_idx, lf) = program.func(fid);
        let MirFunctionKind::Builtin { rust, .. } = &lf.body.kind else {
            self.funcs.push(CompiledFuncKey::TopLevel(fid));
            return;
        };
        if self.builtins.contains_key(&fid) {
            return;
        }
        let dispatch = classify_builtin(program, fid, self.options);
        let callee = match dispatch {
            Bep092Dispatch::NotBep092 => {
                BuiltinCallee::Unimplemented(unimplemented_symbol(lf).to_owned())
            }
            Bep092Dispatch::NativeIntrinsic => BuiltinCallee::NativeIntrinsic,
            Bep092Dispatch::ReflectRenderCause => BuiltinCallee::ReflectRenderCause,
            Bep092Dispatch::LogEmit => BuiltinCallee::LogEmit,
            Bep092Dispatch::RuntimeBuiltin | Bep092Dispatch::ExternalCrate(_) => {
                resolve_bep092_rust_fn_spec(program, fid)
                    .map_or(BuiltinCallee::UnmappedRust, BuiltinCallee::Rust)
            }
        };
        self.builtins.insert(fid, callee);
        match dispatch {
            Bep092Dispatch::NotBep092 => {
                self.register_raw_bytes(unimplemented_symbol(lf).as_bytes());
                return;
            }
            Bep092Dispatch::NativeIntrinsic
            | Bep092Dispatch::ReflectRenderCause
            | Bep092Dispatch::LogEmit => {
                // Only a `rust function` declaration's signature is
                // registered; a `builtin function` one's is not.
                if rust.is_some() {
                    self.visit_signature(&lf.body);
                }
                self.seed_panics_for_native();
                self.seed_reflect_types();
                return;
            }
            Bep092Dispatch::RuntimeBuiltin | Bep092Dispatch::ExternalCrate(_) => {}
        }
        self.visit_signature(&lf.body);
        if let FuncKey::Method { class, .. } = &lf.key {
            self.types.push(*class);
        }
        if rust
            .as_ref()
            .is_some_and(|meta| meta.directives.has(RustDirective::Async))
        {
            self.needs_native_async = true;
        }
        self.seed_panics_for_native();
        if let Bep092Dispatch::ExternalCrate(crate_name) = dispatch {
            let pkg = program.package(*pkg_idx);
            let is_stdlib = matches!(pkg.kind, PackageKind::Language(_));
            if is_stdlib {
                self.needed_rust_crates.insert(crate_name.to_owned());
            }
            self.needed_rust_crate_targets
                .insert(crate::NeededRustCrate {
                    is_stdlib,
                    package: *pkg_idx,
                    crate_name: crate_name.to_owned(),
                });
            // Linker completeness guard: whenever any `rust function` in
            // crate `C` is reachable, mark all classes/enums referenced by
            // every `rust function` and `rust class` in `(pkg, C)` reachable
            // so `program.o` emits every `__baml_class_*` / `__baml_enum_*`
            // symbol that `lib<C>.a` could reference.
            if self.seeded_rust_crates.insert((*pkg_idx, crate_name)) {
                self.seed_rust_crate_types(*pkg_idx, crate_name);
            }
        } else if program.package(*pkg_idx).kind == PackageKind::Language(LangPackage::Reflect) {
            self.seed_reflect_types();
            if let FuncKey::Method { class, name } = &lf.key {
                let td = &program.type_def(*class).1;
                if td.namespace.is_empty() && td.name.as_str() == "Package" {
                    match name.as_str() {
                        "root" => self.seed_package_exports(program.root_package),
                        "_compile" => {
                            self.seeds_macros = true;
                            for pkg_idx in self.seeded_packages.clone() {
                                self.seed_macros(pkg_idx);
                            }
                        }
                        _ => {}
                    }
                }
            }
        } else if program.package(*pkg_idx).kind == PackageKind::Language(LangPackage::Trace) {
            self.seed_trace_types();
        }
    }

    /// Enqueues `fid` as a first-class function value, which needs a
    /// trampoline and a static `RawFunctionObject`.
    fn func_value(&mut self, fid: FuncId) {
        self.enqueue_func(fid);
        if let MirFunctionKind::Builtin { rust, .. } = &self.program.func(fid).1.body.kind {
            if rust.is_none() {
                return;
            }
            let key = CompiledFuncKey::RustValue(fid);
            self.funcs.push(key.clone());
            self.needs_trampoline(key);
            self.function_tags(fid);
        } else {
            self.mark_needs_trampoline_top(fid);
        }
        self.raw_func_values.insert(fid);
    }

    /// Reaches the tags of `fid`, whose function object is part of the static
    /// metadata: their classes, and their builder thunks as function values.
    fn function_tags(&mut self, fid: FuncId) {
        // A thunk has no tags of its own, so this recurses once at most.
        for tag in &self.program.func(fid).1.tags {
            self.types.push(tag.tag_class);
            self.func_value(tag.thunk);
        }
    }

    fn seed_panics_for_native(&mut self) {
        if std::mem::replace(&mut self.seeded_panics, true) {
            return;
        }
        let program = self.program;
        for (raw_idx, (_, td)) in program.type_defs.iter().enumerate() {
            if let LocalTypeDecl::Class(cls) = &td.decl
                && cls.is_panic
            {
                self.types.push(TypeDefId::new(
                    u32::try_from(raw_idx).expect("TypeDefId fits u32"),
                ));
            }
        }
    }

    fn seed_reflect_types(&mut self) {
        if std::mem::replace(&mut self.seeded_reflect_types, true) {
            return;
        }
        for (tid, ns, name) in lang_type_defs(self.program, LangPackage::Reflect) {
            if REFLECT_RUNTIME_TYPES
                .iter()
                .any(|(n, names)| *n == ns && names.contains(&name))
            {
                self.types.push(tid);
            }
        }
    }

    fn seed_trace_types(&mut self) {
        if std::mem::replace(&mut self.seeded_trace_types, true) {
            return;
        }
        for (tid, _, _) in lang_type_defs(self.program, LangPackage::Trace) {
            self.types.push(tid);
        }
    }

    fn seed_macros(&mut self, pkg_idx: PackageIdx) {
        let program = self.program;
        for fid in program.package(pkg_idx).func_range.clone().map(FuncId::new) {
            let body = &program.func(fid).1.body;
            if body.origin == FunctionOrigin::Macro
                && matches!(body.kind, MirFunctionKind::Bytecode(_))
            {
                self.func_value(fid);
            }
        }
    }

    fn seed_package_exports(&mut self, pkg_idx: PackageIdx) {
        if !self.seeded_packages.insert(pkg_idx) {
            return;
        }
        if self.seeds_macros {
            self.seed_macros(pkg_idx);
        }
        self.seed_reflect_types();
        let program = self.program;
        let pkg = program.package(pkg_idx);
        let ordinary_deps: Vec<PackageIdx> = pkg
            .edges
            .iter()
            .map(|e| e.target)
            .filter(|&target| program.package(target).kind == PackageKind::Ordinary)
            .collect();
        self.enqueue_types(pkg.type_def_range.clone().map(TypeDefId::new));
        for fid in pkg.func_range.clone().map(FuncId::new) {
            let lf = &program.func(fid).1;
            let is_callable = matches!(lf.body.kind, MirFunctionKind::Bytecode(_))
                || matches!(lf.body.kind, MirFunctionKind::Builtin { rust: Some(_), .. });
            if !is_callable {
                continue;
            }
            match &lf.key {
                FuncKey::Free(_)
                    if lf.body.origin.is_exported() && lf.body.origin != FunctionOrigin::Macro =>
                {
                    self.func_value(fid);
                }
                FuncKey::Method { .. }
                | FuncKey::InterfaceDefault { .. }
                | FuncKey::DefaultImplMethod { .. }
                | FuncKey::ImplMethod { .. }
                    if self.options.open_world =>
                {
                    self.func_value(fid);
                }
                _ => {}
            }
        }
        if self.options.open_world {
            for &rule_idx in self.impl_rules.for_package(pkg_idx) {
                let (_, rule) = &program.impl_rules[rule_idx];
                self.types.push(rule.interface);
                self.visit_impl_rule(rule.interface, rule_idx);
            }
        }
        for gid in pkg.global_range.clone().map(GlobalId::new) {
            self.globals.push(gid);
        }
        for dep in ordinary_deps {
            self.seed_package_exports(dep);
        }
    }

    fn seed_rust_crate_types(&mut self, pkg_idx: PackageIdx, crate_name: &str) {
        let program = self.program;
        let pkg = program.package(pkg_idx);
        let is_stdlib = matches!(pkg.kind, PackageKind::Language(_));
        if !is_stdlib {
            // Non-stdlib package with a reachable user Rust crate: seed static
            // descriptors for all local `Class` and `Enum` definitions (and
            // direct non-stdlib dependency `Class`/`Enum` definitions) so user
            // Rust code can construct/inspect any local or dependency BAML type.
            let deps = pkg
                .edges
                .iter()
                .map(|e| program.package(e.target))
                .filter(|dep| dep.kind == PackageKind::Ordinary);
            for p in std::iter::once(pkg).chain(deps) {
                for tid in p.type_def_range.clone().map(TypeDefId::new) {
                    if matches!(
                        program.type_def(tid).1.decl,
                        LocalTypeDecl::Class(_) | LocalTypeDecl::Enum(_)
                    ) {
                        self.types.push(tid);
                    }
                }
            }
        } else {
            for tid in pkg.type_def_range.clone().map(TypeDefId::new) {
                if let LocalTypeDecl::Class(cls) = &program.type_def(tid).1.decl
                    && let Some(rust_cls) = &cls.rust
                    && rust_cls
                        .crate_name
                        .as_deref()
                        .or_else(|| default_rust_crate(pkg.kind))
                        == Some(crate_name)
                {
                    self.types.push(tid);
                }
            }
        }
        for fid in pkg.func_range.clone().map(FuncId::new) {
            let lf = &program.func(fid).1;
            if let MirFunctionKind::Builtin { rust: Some(rm), .. } = &lf.body.kind
                && effective_rust_crate(program, pkg.kind, lf, rm) == Some(crate_name)
            {
                self.visit_signature(&lf.body);
                if let FuncKey::Method { class, .. } = &lf.key {
                    self.types.push(*class);
                }
            }
        }

        if !is_stdlib {
            return;
        }

        if crate_name == "std_sap" {
            for (tid, _, _) in lang_type_defs(program, LangPackage::Sap) {
                self.types.push(tid);
            }
            return;
        }

        // Seed additional `baml.*` types that a `std_*` crate constructs dynamically
        // inside `Any`/`unknown`/`json`/`TomlValue` values (not visible in MIR signatures).
        let pred: fn(&[&str], &str) -> bool = match crate_name {
            "std_toml" => |ns, name| {
                ns == ["toml"]
                    || (ns == ["time"]
                        && matches!(
                            name,
                            "ZonedDateTime" | "PlainDateTime" | "PlainDate" | "PlainTime"
                        ))
            },
            "std_csv" => |ns, name| {
                ns == ["csv"]
                    || (ns == ["iter"] && name == "Done")
                    || (ns == ["time"] && matches!(name, "Instant" | "PlainDate" | "PlainDateTime"))
            },
            "std_http" => |ns, name| ns == ["http"] || (ns == ["time"] && name == "Duration"),
            "std_process" => |ns, name| ns == ["sys"] || (ns == ["time"] && name == "Duration"),
            "std_net" => |ns, name| ns == ["net"] || (ns == ["time"] && name == "Duration"),
            "std_ws" => |ns, name| ns == ["ws"] || (ns == ["time"] && name == "Duration"),
            "std_fs" => |ns, _| ns == ["fs"],
            "std_url" => |ns, _| ns == ["url"],
            "std_json" => return self.enqueue_json_errors(),
            _ => return,
        };
        for (tid, ns, name) in lang_type_defs(program, LangPackage::Baml) {
            if pred(&ns, name) {
                self.types.push(tid);
            }
        }
    }

    fn enqueue_json_errors(&mut self) {
        for wk in JSON_ERRORS {
            self.enqueue_types(self.lang.well_known(wk));
        }
    }

    /// Registers the parameter, return and throw types of `func`'s signature.
    fn visit_signature(&mut self, func: &MirFunction) {
        if let Some(RuntimeSignature {
            param_types,
            return_type,
            throws_type,
            ..
        }) = &func.signature
        {
            for ty in param_types.iter().chain([return_type, throws_type]) {
                self.register_template(ty);
            }
        }
    }

    fn needs_trampoline(&mut self, key: CompiledFuncKey) {
        let func = key.resolve(self.program);
        if self.trampoline_keys.insert(key) {
            self.visit_signature(func);
        }
    }

    fn mark_needs_trampoline_top(&mut self, fid: FuncId) {
        if matches!(
            self.program.func(fid).1.body.kind,
            MirFunctionKind::Bytecode(_)
        ) {
            self.needs_trampoline(CompiledFuncKey::TopLevel(fid));
            // Dynamic dispatch can make a function value of it too.
            self.function_tags(fid);
        }
    }

    fn enqueue_types(&mut self, tids: impl IntoIterator<Item = TypeDefId>) {
        for tid in tids {
            self.types.push(tid);
        }
    }

    fn register_raw_bytes(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.raw_bytes.insert(bytes.to_vec());
        }
    }

    /// Registers `key` and, recursively, its components, enqueueing every
    /// nominal type it names.
    fn register_type_key(&mut self, key: &TypeKey) {
        if !self.static_types.insert(key.clone()) {
            return;
        }
        match key {
            TypeKey::Class(tid, args) => {
                self.types.push(*tid);
                for a in args {
                    self.register_type_key(a);
                }
            }
            TypeKey::Interface(tid, args, assoc) => {
                self.types.push(*tid);
                for a in args.iter().chain(assoc.iter().map(|(_, t)| t)) {
                    self.register_type_key(a);
                }
            }
            TypeKey::Enum(tid) | TypeKey::EnumVariant(tid, _) | TypeKey::TypeAlias(tid) => {
                self.types.push(*tid);
            }
            TypeKey::Array(inner) | TypeKey::Optional(inner) => self.register_type_key(inner),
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
                for (_, p, _) in params {
                    self.register_type_key(p);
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
                self.types.push(*iface);
                for a in iface_args.iter().chain(iface_assoc.iter().map(|(_, t)| t)) {
                    self.register_type_key(a);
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

    fn register_template(&mut self, ty: &TyTemplate) {
        self.register_type_key(&template_to_type_key(ty));
    }

    fn register_runtime_ty(&mut self, ty: &RuntimeTy) {
        self.register_type_key(&runtime_ty_to_type_key(ty));
    }

    fn run_worklist(&mut self) {
        loop {
            if let Some(key) = self.funcs.pop() {
                self.visit_compiled_func(&key);
            } else if let Some(tid) = self.types.pop() {
                self.visit_type_def(tid);
            } else if let Some(gid) = self.globals.pop() {
                self.register_runtime_ty(&self.program.global(gid).1.ty);
            } else {
                break;
            }
        }
    }

    fn visit_type_def(&mut self, tid: TypeDefId) {
        let program = self.program;
        match &program.type_def(tid).1.decl {
            LocalTypeDecl::Class(cls) => {
                self.register_type_key(&TypeKey::Class(tid, Vec::new()));
                for field in &cls.fields {
                    self.register_runtime_ty(&field.ty);
                    self.register_template(&field.template);
                    for tag in &field.tags {
                        self.types.push(tag.tag_class);
                        self.func_value(tag.thunk);
                    }
                }
                for tag in &cls.tags {
                    self.types.push(tag.tag_class);
                    self.func_value(tag.thunk);
                }
                self.attach_hooks(tid, cls.cleanup);
            }
            LocalTypeDecl::Enum(en) => {
                self.register_type_key(&TypeKey::Enum(tid));
                for variant in &en.variants {
                    for tag in &variant.tags {
                        self.types.push(tag.tag_class);
                        self.func_value(tag.thunk);
                    }
                }
                for tag in &en.tags {
                    self.types.push(tag.tag_class);
                    self.func_value(tag.thunk);
                }
                self.attach_hooks(tid, None);
            }
            LocalTypeDecl::Interface(iface) => {
                self.register_type_key(&TypeKey::Interface(tid, Vec::new(), Vec::new()));
                for f in &iface.fields {
                    self.register_runtime_ty(&f.ty);
                }
                for req in &iface.requires {
                    self.types.push(req.name);
                    for ty in req
                        .generics
                        .iter()
                        .chain(req.associated_types.iter().map(|(_, t)| t))
                    {
                        self.register_type_key(&interface_req_ty_to_type_key(tid, iface, ty));
                    }
                }
            }
            LocalTypeDecl::RecursiveTypeAlias { definition } => {
                self.register_type_key(&TypeKey::TypeAlias(tid));
                self.register_template(definition.as_ty_template());
                return;
            }
        }
        // Impl rules apply once their interface and nominal implementor, if
        // any, are both reachable. Consult the O(1) index for rules mentioning
        // `tid` as interface or nominal implementor.
        for &idx in self.impl_rules.for_interface(tid) {
            let (_, rule) = &program.impl_rules[idx];
            let implementor = match &rule.for_ty_pattern {
                TyTemplate::Class(cid, _) | TyTemplate::Enum(cid) => Some(*cid),
                _ => None,
            };
            if implementor.is_none_or(|cid| self.types.seen.contains(&cid)) {
                self.visit_impl_rule(rule.interface, idx);
            }
        }
        for &idx in self.impl_rules.for_implementor(tid) {
            let (_, rule) = &program.impl_rules[idx];
            if self.types.seen.contains(&rule.interface) {
                self.visit_impl_rule(rule.interface, idx);
            }
        }
    }

    /// Records a virtual call of `method` through `iface`. Only interface
    /// default methods actually called are enqueued (a plain `for..in` loop
    /// must not drag in all 30 unused `Iterator` adapter defaults).
    fn record_virtual_call(&mut self, iface_id: TypeDefId, method: &str) {
        self.types.push(iface_id);
        if !self
            .called_iface_methods
            .insert((iface_id, method.to_owned()))
        {
            return;
        }
        let LocalTypeDecl::Interface(iface) = &self.program.type_def(iface_id).1.decl else {
            return;
        };
        if let Some(m) = iface.methods.iter().find(|m| m.name.as_str() == method) {
            if let Some(fid) = iface.method_default(m) {
                self.enqueue_func(fid);
                self.mark_needs_trampoline_top(fid);
            }
            if let Some(fid) = iface.default_impl_method(m) {
                self.enqueue_func(fid);
                self.mark_needs_trampoline_top(fid);
            }
        }
    }

    /// Records virtual calls of `methods` through the `baml.*` interface `ty`.
    fn call_named_iface(&mut self, ty: NamedType, methods: &[&str]) {
        if let Some(tid) = self.lang.named(ty) {
            for method in methods {
                self.record_virtual_call(tid, method);
            }
        }
    }

    /// The hasher calls of a structural hash: through `Hasher`, with a fresh
    /// `DefaultHasher`.
    fn use_default_hasher(&mut self, hasher_fns: &[usize]) {
        self.enqueue_types(self.lang.well_known(WellKnownType::DefaultHasher));
        for &i in hasher_fns {
            if let Some(fid) = self.lang.hasher_fns[i] {
                self.enqueue_func(fid);
            }
        }
        self.call_named_iface(NamedType::Hasher, &["write", "finish"]);
    }

    fn attach_hooks(&mut self, tid: TypeDefId, cleanup: Option<FuncId>) {
        let program = self.program;
        let mut hooks: Hooks<FuncId> = [None; HookKind::ALL.len()];
        hooks[HookKind::Cleanup as usize] = cleanup;
        if let Some(fid) = cleanup {
            self.enqueue_func(fid);
        }
        // Structural hooks are the methods of the impl rules for `tid` of `FromJson`,
        // `ToJson`, `Equals` and `ToString`.
        //
        // A `ClassObject` `$hook.*` entry is invoked unconditionally for *every*
        // instance of `tid` without checking type-argument patterns or generic
        // bounds (`lookup_class_hook`). Only attach rules that hold for ALL
        // instantiations of `tid` (unconstrained `TypeArgRef(0..N)` and no
        // `generic_param_bounds`); specialized impls (e.g. `Boxed<PkgA>`, `Wrap<int>`)
        // and conditional impls (e.g. `implements<H extends HeadDisplay> ToString for Outer<H>`)
        // must NOT be attached unconditionally (`SEED-06`), otherwise calling
        // `.to_string()` / `==` / `.hash()` / `to_json()` on a non-matching instantiation
        // invokes the specialized body with the wrong field layout.
        //
        // Instead, specialized/conditional structural rules are registered on their
        // `InterfaceObject` (with compiled method trampolines) so `bex2_runtime`
        // performs type-aware dispatch for matching instances even when nested inside
        // containers or class fields, while non-matching instances fall back to
        // structural behavior.
        for &rule_idx in self.impl_rules.for_implementor(tid) {
            let (_, rule) = &program.impl_rules[rule_idx];
            let Some(kind) = builtin_hook_interface(program, rule.interface) else {
                continue;
            };
            let applies_unconditionally = rule.interface_args.is_empty()
                && rule.generic_param_bounds.iter().all(Vec::is_empty)
                && match &rule.for_ty_pattern {
                    TyTemplate::Enum(_) => true,
                    TyTemplate::Class(_, args) => args.iter().enumerate().all(
                        |(i, a)| matches!(a, TyTemplate::TypeArgRef(slot) if *slot as usize == i),
                    ),
                    _ => false,
                };
            for &method_name in kind.hook_methods() {
                let Some(&(_, fid)) = rule.methods.iter().find(|(n, _)| n.as_str() == method_name)
                else {
                    continue;
                };
                let hook = match (kind, method_name) {
                    // Never register compiler-synthesized structural default
                    // `FromJson` impls in `CLASS_HOOK_FROM_JSON`: `json.rs`'s
                    // `decode_class` already decodes fields structurally with
                    // full `child_type_args` (`NB-46`).
                    (BuiltinHookInterface::FromJson, _)
                        if program.func(fid).1.body.origin.is_auto_derived() =>
                    {
                        continue;
                    }
                    (BuiltinHookInterface::FromJson, _) => HookKind::FromJson,
                    (BuiltinHookInterface::ToJson, _) => HookKind::ToJson,
                    (BuiltinHookInterface::Equals, "eq") => HookKind::Eq,
                    (BuiltinHookInterface::Equals, "hash") => {
                        self.use_default_hasher(&[HASHER_NEW, HASHER_FINISH]);
                        HookKind::Hash
                    }
                    (BuiltinHookInterface::ToString, _) => HookKind::ToString,
                    _ => continue,
                };
                // `FromJson` is static (there is no `self` instance carrying
                // realized type arguments), so for any generic class we must
                // route it through the `InterfaceObject` trampoline path where
                // `resolve_custom_from_json_hook` realizes the type-arg frame.
                let is_generic_class =
                    matches!(&rule.for_ty_pattern, TyTemplate::Class(_, args) if !args.is_empty());
                if applies_unconditionally && !(hook == HookKind::FromJson && is_generic_class) {
                    hooks[hook as usize] = Some(fid);
                    self.enqueue_func(fid);
                } else {
                    self.types.push(rule.interface);
                    self.visit_impl_rule(rule.interface, rule_idx);
                    self.enqueue_func(fid);
                    self.mark_needs_trampoline_top(fid);
                }
            }
        }
        if hooks.iter().any(Option::is_some) {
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
        // The rule's target type and interface type arguments are registered so
        // `ImplRuleObject::interface_args` preserves concrete types for double dispatch.
        let rule = &self.program.impl_rules[rule_idx].1;
        let ControlFlow::Continue(()) = Refs {
            st: self,
            func: None,
        }
        .visit_impl_rule(rule);
        for slot in 0..rule.generic_arity {
            self.register_type_key(&TypeKey::TypeArgRef(
                u32::try_from(slot).expect("rule generic_arity fits u32"),
            ));
        }
    }

    fn visit_compiled_func(&mut self, key: &CompiledFuncKey) {
        let func = key.resolve(self.program);
        let body = bytecode_body(func);
        for elem in array_dest_elems(body, type_param_names(func)) {
            self.register_template(&elem);
        }
        let path = match key {
            CompiledFuncKey::TopLevel(_) | CompiledFuncKey::RustValue(_) => &[][..],
            CompiledFuncKey::Lambda { path, .. } => path,
        };
        let mut refs = Refs {
            st: self,
            func: Some((key.root(), path)),
        };
        for block in &body.blocks {
            let ControlFlow::Continue(()) = refs.visit_block(block);
        }
    }

    /// Registers the declarations the lowering of a heap op loads or names.
    fn visit_heap_op(&mut self, lowering: Lowering) {
        let (args, hint) = match lowering {
            Lowering::Rt { args, hint, .. } => (args, hint),
            Lowering::ArrayAtFast | Lowering::ChannelSend => return,
            Lowering::ChannelTryRecv => {
                self.enqueue_types(self.lang.named(NamedType::ChannelClosed));
                self.enqueue_types(self.lang.named(NamedType::ChannelEmpty));
                return;
            }
            Lowering::ChannelRecv => {
                self.enqueue_types(self.lang.named(NamedType::ChannelClosed));
                return;
            }
            Lowering::ChannelRecvTimeout => {
                self.enqueue_types(self.lang.named(NamedType::ChannelClosed));
                self.enqueue_types(self.lang.named(NamedType::Timeout));
                return;
            }
            Lowering::Unimplemented(name) => return self.register_raw_bytes(name.as_bytes()),
        };
        for &arg in args {
            match arg {
                Opnd::Class(ty) | Opnd::Enum(ty) => self.enqueue_types(self.lang.named(ty)),
                Opnd::OrderingEnum => {
                    self.enqueue_types(self.lang.well_known(WellKnownType::OrderingEnum));
                }
                Opnd::Iface(ty, method) => self.call_named_iface(ty, &[method]),
                Opnd::DefaultHasher => self.use_default_hasher(&[0, 1, 2]),
                Opnd::BinaryOps => {
                    for (ty, method) in BINARY_OPS {
                        self.call_named_iface(ty, &[method]);
                    }
                }
                Opnd::M
                | Opnd::V(_)
                | Opnd::I(_)
                | Opnd::K(_)
                | Opnd::Shielded
                | Opnd::IOr0(_)
                | Opnd::VOr0(_)
                | Opnd::TypeArg
                | Opnd::LateTypeArg
                | Opnd::DestListElemTy => {}
            }
        }
        match hint {
            Some(ReachHint::JsonErrors) => self.enqueue_json_errors(),
            None => {}
        }
    }

    fn finish(self, init_funcs: Vec<FuncId>) -> ReachableSet {
        let program = self.program;
        let keys: Vec<CompiledFuncKey> = self.funcs.seen.into_iter().collect();
        let bodies: Vec<(&MirFunction, &MirFunctionBody)> = keys
            .iter()
            .map(|key| {
                let func = key.resolve(program);
                (func, bytecode_body(func))
            })
            .collect();

        // Class hook parameters stay boxed: dynamic hook inputs may mismatch
        // (e.g. `FromJson`).
        let hook_fids: FxHashSet<FuncId> = self
            .class_hooks
            .values()
            .flatten()
            .flatten()
            .copied()
            .collect();
        let mut abis: Vec<(Vec<CallValAbi>, CallValAbi)> = keys
            .iter()
            .zip(&bodies)
            .map(|(key, &(func, body))| {
                let is_hook =
                    matches!(key, CompiledFuncKey::TopLevel(fid) if hook_fids.contains(fid));
                initial_call_abi(func, body, is_hook)
            })
            .collect();
        // A parameter that some direct call omits, or passes as
        // `Constant::OmittedArg`, stays boxed too.
        for (_, body) in &bodies {
            for term in body.blocks.iter().filter_map(|bb| bb.terminator.as_ref()) {
                let (
                    Some(callee),
                    Terminator::Call {
                        has_trace,
                        args,
                        ntypeargs,
                        ..
                    },
                ) = (term.direct_callee(), term)
                else {
                    continue;
                };
                let Some(callee) = top_level_id(&keys, callee) else {
                    continue;
                };
                let end = args.len().saturating_sub(usize::from(*has_trace));
                let values = &args[(*ntypeargs).min(end)..end];
                for (i, abi) in abis[callee.as_usize()].0.iter_mut().enumerate() {
                    if values
                        .get(i)
                        .is_none_or(|op| matches!(op, Operand::Constant(Constant::OmittedArg)))
                    {
                        *abi = CallValAbi::Boxed;
                    }
                }
            }
        }

        let builtins = self.builtins;
        let can_throw = compute_can_throw(&keys, &bodies, &builtins);

        let trampoline_funcs = self
            .trampoline_keys
            .iter()
            .filter_map(|k| keys.binary_search(k).ok().map(CompiledFuncId::new))
            .collect();
        let raw_func_values = self.raw_func_values.into_iter().collect();
        let class_hooks = self
            .class_hooks
            .into_iter()
            .map(|(tid, hooks)| {
                (
                    tid,
                    hooks.map(|h| h.and_then(|fid| top_level_id(&keys, fid))),
                )
            })
            .collect();
        let lang = self.lang.reachable(&self.types.seen, |fid| {
            matches!(
                builtins.get(&fid),
                Some(BuiltinCallee::Rust(_) | BuiltinCallee::UnmappedRust)
            )
        });

        let funcs = keys
            .into_iter()
            .zip(bodies)
            .zip(abis)
            .zip(can_throw)
            .enumerate()
            .map(
                |(idx, (((key, (func, body)), (param_abis, ret_abi)), can_throw))| {
                    let display_and_pkg = |fid: FuncId| {
                        let (pkg_idx, lf) = program.func(fid);
                        let pkg = program.package(*pkg_idx).display_name.as_str();
                        (
                            pkg,
                            format_func_display_name(program, *pkg_idx, &lf.key),
                            func_display_name_includes_pkg(&lf.key),
                        )
                    };
                    let (symbol_name, display_name) = match &key {
                        CompiledFuncKey::TopLevel(fid) => {
                            let (pkg, disp, already_qualified) = display_and_pkg(*fid);
                            let sym =
                                format_baml_fn_symbol(fid.raw(), "", pkg, &disp, already_qualified);
                            (sym, disp)
                        }
                        CompiledFuncKey::RustValue(fid) => {
                            let (pkg, disp, already_qualified) = display_and_pkg(*fid);
                            let sym = format_baml_fn_symbol(
                                fid.raw(),
                                "_value",
                                pkg,
                                &disp,
                                already_qualified,
                            );
                            (sym, disp)
                        }
                        CompiledFuncKey::Lambda { root, path } => {
                            let (pkg, disp, already_qualified) = display_and_pkg(*root);
                            let suffix = path.iter().fold(String::new(), |mut s, p| {
                                let _ = write!(s, "_{p}");
                                s
                            });
                            let tag = format!("_lam{suffix}");
                            let sym = format_baml_fn_symbol(
                                root.raw(),
                                &tag,
                                pkg,
                                &disp,
                                already_qualified,
                            );
                            (sym, format!("{disp}#lambda{suffix}"))
                        }
                    };
                    let (type_arity, required_incoming_type_args, body_required_type_args) =
                        type_slots(func, body);
                    let is_stdlib = matches!(
                        program.package(program.func(key.root()).0).kind,
                        PackageKind::Language(_)
                    );
                    CompiledFuncSpec {
                        id: CompiledFuncId::new(idx),
                        key,
                        symbol_name,
                        display_name,
                        type_arity,
                        required_incoming_type_args,
                        body_required_type_args,
                        param_abis,
                        ret_abi,
                        can_throw,
                        is_stdlib,
                        block_count: body.blocks.len(),
                        stmt_count: body.blocks.iter().map(|b| b.statements.len()).sum(),
                    }
                },
            )
            .collect();

        ReachableSet {
            funcs,
            builtins,
            needs_native_async: self.needs_native_async,
            trampoline_funcs,
            raw_func_values,
            types: self.types.seen.into_iter().collect(),
            lang,
            needed_rust_crates: self.needed_rust_crates,
            needed_rust_crate_targets: self.needed_rust_crate_targets.into_iter().collect(),
            class_hooks,
            interface_rules: self.interface_rules,
            init_funcs,
            strings: Interned::new(self.strings),
            raw_bytes: Interned::new(self.raw_bytes),
            static_types: Interned::new(self.static_types),
        }
    }
}

/// Registers everything a compiled body, or an impl rule, refers to.
struct Refs<'s, 'a> {
    st: &'s mut ReachState<'a>,
    /// The root and lambda path of the walked body; `None` for an impl rule.
    func: Option<(FuncId, &'s [usize])>,
}

impl<'s> Refs<'s, '_> {
    fn func(&self) -> (FuncId, &'s [usize]) {
        self.func
            .expect("only bodies refer to lambdas and the current package")
    }
}

impl<'m> MirVisitor<'m> for Refs<'_, '_> {
    fn visit_type_def(&mut self, id: &TypeDefId) -> Flow {
        self.st.types.push(*id);
        CONTINUE
    }

    fn visit_func(&mut self, id: &FuncId, use_: FuncUse) -> Flow {
        match use_ {
            FuncUse::GlobalInitializer => self.st.enqueue_func(*id),
            FuncUse::ImplMethod => {
                self.st.enqueue_func(*id);
                self.st.mark_needs_trampoline_top(*id);
            }
            _ => self.st.func_value(*id),
        }
        CONTINUE
    }

    fn visit_global(&mut self, id: &GlobalId, _use: GlobalUse) -> Flow {
        self.st.globals.push(*id);
        CONTINUE
    }

    fn visit_lambda_ref(&mut self, index: &usize) -> Flow {
        let (root, path) = self.func();
        let key = CompiledFuncKey::Lambda {
            root,
            path: [path, &[*index]].concat(),
        };
        self.st.funcs.push(key.clone());
        self.st.needs_trampoline(key);
        CONTINUE
    }

    fn visit_template(&mut self, ty: &'m TyTemplate) -> Flow {
        self.st.register_template(ty);
        CONTINUE
    }

    fn visit_realized_ty(&mut self, ty: &'m RealizedTy) -> Flow {
        self.st.register_template(ty.as_ty_template());
        CONTINUE
    }

    /// A body registers an interface's type arguments only where it calls
    /// through the interface.
    fn visit_template_interface(&mut self, iface: &'m TyTemplateInterface) -> Flow {
        self.st.types.push(iface.name);
        CONTINUE
    }

    fn visit_type_test(&mut self, test: &'m TypeTest) -> Flow {
        if let TypeTest::Template(TyTemplate::Literal(Literal::String(s), _)) = test {
            self.st.strings.insert(s.clone());
        }
        self.st.register_template(&test.template());
        CONTINUE
    }

    fn visit_constant(&mut self, constant: &'m Constant) -> Flow {
        match constant {
            Constant::String(s) => {
                self.st.strings.insert(s.clone());
            }
            // Lowering reads a bigint that does not fit `i64` from its LE bytes.
            Constant::Bigint(n) if i64::try_from(n).is_err() => {
                self.st.register_raw_bytes(&n.to_signed_bytes_le());
            }
            _ => return self.super_constant(constant),
        }
        CONTINUE
    }

    fn visit_rvalue(&mut self, rvalue: &'m Rvalue) -> Flow {
        match rvalue {
            Rvalue::Aggregate {
                kind:
                    AggregateKind::Class {
                        class,
                        type_arg_templates,
                        ..
                    },
                ..
            } if self.st.lang.named(NamedType::Plan) == Some(*class)
                && type_arg_templates.len() >= 2 =>
            {
                self.st.register_template(&TyTemplate::Future(
                    Box::new(type_arg_templates[0].clone()),
                    Box::new(type_arg_templates[1].clone()),
                ));
            }
            Rvalue::SatisfiesBound { bound, .. } => self.st.register_template(&bound.to_template()),
            Rvalue::MakeVirtualBoundMethod { iface, method, .. }
            | Rvalue::MakeVirtualFunction { iface, method, .. } => self.call_iface(iface, method),
            Rvalue::LoadType { template, .. } => return self.visit_template(template),
            Rvalue::Uint8Array(bytes) => self.st.register_raw_bytes(bytes),
            Rvalue::PackageConst(slot) => {
                let pkg_idx = PackageIdx::new(slot.0);
                self.st.seed_package_exports(pkg_idx);
            }
            Rvalue::Heap { op, .. } => self.st.visit_heap_op(op.lowering()),
            _ => {}
        }
        self.super_rvalue(rvalue)
    }

    fn visit_terminator(&mut self, term: &'m Terminator) -> Flow {
        // A direct callee is called, not used as a function value.
        if let (
            Some(fid),
            Terminator::Call {
                callee: Operand::Constant(callee),
                args,
                ..
            },
        ) = (term.direct_callee(), term)
        {
            self.st.enqueue_func(fid);
            if let Constant::GenericFunction { type_args, .. } = callee {
                for ty in type_args {
                    self.visit_realized_ty(ty)?;
                }
            }
            for arg in args {
                self.visit_operand(arg)?;
            }
            return CONTINUE;
        }
        match term {
            Terminator::CallValue { layout, .. } if layout.0.iter().any(Option::is_some) => {
                self.st.register_raw_bytes(&encode_call_layout(layout));
            }
            Terminator::VirtualCall {
                layout,
                iface,
                method,
                ..
            } => {
                if layout.0.iter().any(Option::is_some) {
                    self.st.register_raw_bytes(&encode_call_layout(layout));
                }
                self.call_iface(iface, method);
            }
            Terminator::Spawn { .. } => {
                self.st.enqueue_types(self.st.lang.named(NamedType::Plan));
            }
            Terminator::HeapCall { op, .. } => self.st.visit_heap_op(op.lowering()),
            // `arm_names` are debug labels: only the key of an executable arm
            // makes its class reachable.
            Terminator::Switch {
                discriminant, arms, ..
            } => {
                self.visit_operand(discriminant)?;
                for (key, _) in arms {
                    if let SwitchKey::Class(class) = key {
                        self.visit_type_def(class)?;
                    }
                }
                return CONTINUE;
            }
            _ => {}
        }
        self.super_terminator(term)
    }
}

impl Refs<'_, '_> {
    fn call_iface(&mut self, iface: &TyTemplateInterface, method: &str) {
        self.st.record_virtual_call(iface.name, method);
        for ty in &iface.generics {
            self.st.register_template(ty);
        }
    }
}

/// `(type_arity, required_incoming_type_args, body_required_type_args)` of a
/// body, from the frame slots its signature, `BindType`s and templates use.
fn type_slots(func: &MirFunction, body: &MirFunctionBody) -> (usize, usize, u16) {
    struct SlotRefs(Vec<usize>);
    impl<'m> MirVisitor<'m> for SlotRefs {
        fn visit_template(&mut self, ty: &'m TyTemplate) -> Flow {
            ty.for_each_type_arg_ref(&mut |slot| self.0.push(slot as usize));
            CONTINUE
        }
    }
    let names = type_param_names(func);
    let mut refs = SlotRefs(Vec::new());
    for block in &body.blocks {
        let ControlFlow::Continue(()) = refs.visit_block(block);
    }
    for elem in array_dest_elems(body, names) {
        let ControlFlow::Continue(()) = refs.visit_template(&elem);
    }
    let bound: Vec<usize> = body
        .blocks
        .iter()
        .flat_map(|bb| &bb.statements)
        .filter_map(|stmt| match stmt.kind {
            StatementKind::Intrinsic {
                op: IntrinsicOp::BindType { slot, .. },
                ..
            } => Some(slot as usize),
            _ => None,
        })
        .collect();
    let below = |limit: usize| {
        refs.0
            .iter()
            .filter(|&&slot| slot < limit)
            .map(|slot| slot + 1)
            .max()
            .unwrap_or(0)
    };
    let type_arity = names
        .len()
        .max(bound.iter().map(|slot| slot + 1).max().unwrap_or(0))
        .max(below(usize::MAX));
    let required_incoming = below(bound.iter().copied().min().unwrap_or(usize::MAX));
    let body_required =
        u16::try_from(below(names.len())).expect("body_required_type_args fits u16");
    (type_arity, required_incoming, body_required)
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

/// Computes conservative initial `(param_abis, ret_abi)` for a single bytecode
/// function. Any defaulted, potentially-omitted, non-scalar, or class-hook
/// parameter stays `CallValAbi::Boxed`. Parameter `i` lives in `locals[1 + i]`.
fn initial_call_abi(
    func: &MirFunction,
    body: &MirFunctionBody,
    is_class_hook: bool,
) -> (Vec<CallValAbi>, CallValAbi) {
    let mut param_abis = vec![CallValAbi::Boxed; func.arity];
    let Some(sig) = &func.signature else {
        return (param_abis, CallValAbi::Boxed);
    };
    if !is_class_hook {
        let omission_tested: Vec<Local> = body
            .blocks
            .iter()
            .flat_map(|bb| &bb.statements)
            .filter_map(|stmt| match &stmt.kind {
                StatementKind::Assign {
                    value: Rvalue::IsOmitted(place),
                    ..
                } => place.base_local(),
                _ => None,
            })
            .collect();
        for (i, abi) in param_abis.iter_mut().enumerate() {
            if let (Some(ty), Some(local)) = (sig.param_types.get(i), body.locals.get(1 + i))
                && sig.param_has_default.get(i) == Some(&false)
                && !local.maybe_omitted
                && !omission_tested.contains(&Local(1 + i))
            {
                *abi = strict_scalar_call_abi(ty, &local.ty);
            }
        }
    }
    let ret_abi = body.locals.first().map_or(CallValAbi::Boxed, |ret| {
        strict_scalar_call_abi(&sig.return_type, &ret.ty)
    });
    (param_abis, ret_abi)
}

/// Finds whether a body can throw by itself, collecting its direct callees.
struct LocalThrows<'r> {
    keys: &'r [CompiledFuncKey],
    builtins: &'r BTreeMap<FuncId, BuiltinCallee>,
    callees: &'r mut Vec<CompiledFuncId>,
}

impl<'m> MirVisitor<'m, ()> for LocalThrows<'_> {
    /// A dropped place is not read.
    fn visit_place(&mut self, place: &'m Place, use_: PlaceUse) -> ControlFlow<()> {
        if use_ == PlaceUse::Drop {
            ControlFlow::Continue(())
        } else {
            self.super_place(place, use_)
        }
    }

    /// An index can be out of bounds.
    fn visit_local(&mut self, _local: &Local, use_: LocalUse) -> ControlFlow<()> {
        if use_ == LocalUse::Index {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    }

    fn visit_statement_kind(&mut self, kind: &'m StatementKind) -> ControlFlow<()> {
        if matches!(kind, StatementKind::VirtualFieldStore { .. }) {
            return ControlFlow::Break(());
        }
        self.super_statement_kind(kind)
    }

    fn visit_rvalue(&mut self, rvalue: &'m Rvalue) -> ControlFlow<()> {
        let throws = match rvalue {
            Rvalue::Map(..)
            | Rvalue::VirtualFieldAccess { .. }
            | Rvalue::SatisfiesBound { .. }
            | Rvalue::MakeVirtualBoundMethod { .. }
            | Rvalue::MakeVirtualFunction { .. }
            | Rvalue::PackageConst(_) => true,
            Rvalue::Heap { op, .. } => op.may_throw(),
            Rvalue::BinaryOp { op, kind, .. } => matches!(
                (kind, op),
                (
                    OperandKind::Int | OperandKind::Bigint,
                    BinOp::Div | BinOp::Mod | BinOp::Shl | BinOp::Shr,
                )
            ),
            _ => false,
        };
        if throws {
            return ControlFlow::Break(());
        }
        self.super_rvalue(rvalue)
    }

    fn visit_terminator(&mut self, term: &'m Terminator) -> ControlFlow<()> {
        match term {
            Terminator::Throw { .. }
            | Terminator::Rethrow { .. }
            | Terminator::Unreachable
            | Terminator::CallValue { .. }
            | Terminator::VirtualCall { .. }
            | Terminator::Spawn { .. }
            | Terminator::Await { .. }
            | Terminator::HeapCall { .. } => return ControlFlow::Break(()),
            Terminator::Call { .. } => {
                let Some(fid) = term.direct_callee() else {
                    return ControlFlow::Break(());
                };
                if let Some(callee) = top_level_id(self.keys, fid) {
                    self.callees.push(callee);
                } else if !matches!(
                    self.builtins.get(&fid),
                    Some(BuiltinCallee::Rust(Bep092RustFnSpec {
                        abi: RustCallAbi::BareScalar {
                            catch_unwind: false,
                            ..
                        },
                        ..
                    }))
                ) {
                    return ControlFlow::Break(());
                }
            }
            _ => {}
        }
        self.super_terminator(term)
    }
}

/// Conservative fixed point of `can_throw` over all compiled functions. A
/// function cannot throw only if it is a call-free, loop-free leaf (no
/// prologue stack check) whose code and direct callees cannot throw.
fn compute_can_throw(
    keys: &[CompiledFuncKey],
    bodies: &[(&MirFunction, &MirFunctionBody)],
    builtins: &BTreeMap<FuncId, BuiltinCallee>,
) -> Vec<bool> {
    let mut edges: Vec<Vec<CompiledFuncId>> = vec![Vec::new(); bodies.len()];
    let mut can_throw: Vec<bool> = bodies
        .iter()
        .zip(&mut edges)
        .map(|(&(_, body), callees)| {
            crate::safepoint::analyze_safepoint_points(body).needs_prologue_check || {
                let mut local = LocalThrows {
                    keys,
                    builtins,
                    callees,
                };
                body.blocks
                    .iter()
                    .any(|bb| local.visit_block(bb).is_break())
            }
        })
        .collect();
    loop {
        let mut changed = false;
        for (caller, callees) in edges.iter().enumerate() {
            if !can_throw[caller] && callees.iter().any(|callee| can_throw[callee.as_usize()]) {
                can_throw[caller] = true;
                changed = true;
            }
        }
        if !changed {
            return can_throw;
        }
    }
}
/// Renders a human-readable display name for a [`FuncKey`] inside `program`.
pub fn format_func_display_name(
    program: &LinkedMirProgram,
    pkg_idx: baml_mir_linker::PackageIdx,
    key: &FuncKey,
) -> String {
    let pkg_name = program.package(pkg_idx).display_name.as_str();
    match key {
        FuncKey::Free(wire) => {
            let path: Vec<&str> = wire
                .namespace()
                .iter()
                .chain([wire.name()])
                .map(baml_base::Name::as_str)
                .collect();
            path.join(".")
        }
        FuncKey::Method { class: owner, name }
        | FuncKey::InterfaceDefault {
            interface: owner,
            name,
        }
        | FuncKey::DefaultImplMethod {
            interface: owner,
            name,
        } => format!("{}.{name}", program.type_def(*owner).1.name),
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
        FuncKey::TagThunk {
            owner,
            member,
            index,
        } => {
            let owner_name = program.type_def(*owner).1.name.as_str();
            match member {
                Some(m) => format!("{owner_name}.$m{m}.$tag_{index}"),
                None => format!("{owner_name}.$tag_{index}"),
            }
        }
        FuncKey::FunctionTagThunk { function, index } => format!(
            "{}.$tag_{index}",
            format_func_display_name(program, pkg_idx, function)
        ),
    }
}

/// Returns `true` iff [`format_func_display_name`] already prefixes the
/// returned display name with `{pkg_name}.` (synthetic package/global/test
/// initializer keys). User functions in a namespace whose leading segment
/// happens to equal `pkg_name` (e.g. `namespace app { function foo() }` inside
/// package `app`) return `false` so their package prefix is preserved.
#[inline]
pub const fn func_display_name_includes_pkg(key: &FuncKey) -> bool {
    matches!(
        key,
        FuncKey::GlobalInit(_) | FuncKey::PackageInit | FuncKey::TestInit
    )
}

/// Formats the human-readable package-qualified BAML function name
/// (e.g. `app::apple`, `app::$init`, `app::app::foo`, `baml_mir_linker::MirLinker::link`).
pub fn format_baml_fn_qualified_name(
    pkg_name: &str,
    display_name: &str,
    already_qualified: bool,
) -> String {
    let qualified = if !pkg_name.is_empty() && !already_qualified {
        format!("{pkg_name}.{display_name}")
    } else {
        display_name.to_string()
    };
    qualified.replace('.', "::")
}

/// Formats a readable, linker-safe Cranelift symbol name for a compiled BAML
/// function (`__baml_fn_<id>[tag]__<sanitized_pkg_and_name>`), keeping the
/// unique `<id>` prefix for collision-free linkage while enabling `dladdr`,
/// `sample`, Instruments, and `lldb` to display real BAML function names.
pub fn format_baml_fn_symbol(
    fid_raw: u32,
    tag: &str,
    pkg_name: &str,
    display_name: &str,
    already_qualified: bool,
) -> String {
    const MAX_SUFFIX_LEN: usize = 80;
    let qualified: String = if !pkg_name.is_empty() && !already_qualified {
        format!("{pkg_name}.{display_name}")
    } else {
        display_name.to_string()
    };

    let bytes = qualified.as_bytes();
    let mut suffix = String::with_capacity(bytes.len().min(MAX_SUFFIX_LEN));
    let mut trailing_underscores = 0usize;
    let mut i = 0usize;
    while i < bytes.len() && suffix.len() < MAX_SUFFIX_LEN {
        let b = bytes[i];
        if b.is_ascii_alphanumeric() {
            suffix.push(b as char);
            trailing_underscores = 0;
            i += 1;
        } else if b == b'.' || (b == b':' && i + 1 < bytes.len() && bytes[i + 1] == b':') {
            if !suffix.is_empty() {
                while trailing_underscores < 2 && suffix.len() < MAX_SUFFIX_LEN {
                    suffix.push('_');
                    trailing_underscores += 1;
                }
            }
            i += if b == b':' { 2 } else { 1 };
        } else {
            if !suffix.is_empty() && trailing_underscores < 1 {
                suffix.push('_');
                trailing_underscores += 1;
            }
            i += 1;
        }
    }
    let trimmed = suffix.trim_end_matches('_');
    if trimmed.is_empty() {
        format!("__baml_fn_{fid_raw}{tag}")
    } else {
        format!("__baml_fn_{fid_raw}{tag}__{trimmed}")
    }
}

/// Resolves the BEP-092 C symbol name and calling convention of a `rust
/// function` with a C symbol; `None` when its key has no C symbol.
fn resolve_bep092_rust_fn_spec(
    program: &LinkedMirProgram,
    fid: FuncId,
) -> Option<Bep092RustFnSpec> {
    let (pkg_idx, lf) = program.func(fid);
    let MirFunctionKind::Builtin {
        rust: Some(rust_meta),
        ..
    } = &lf.body.kind
    else {
        unreachable!("only `rust function`s have a C symbol")
    };
    let pkg_sym_id = crate::static_meta::package_symbol_id(program.package(*pkg_idx));
    let (symbol_name, is_rust_class_method) = match &lf.key {
        FuncKey::Free(wire) => (
            mangle_rust_free_fn(&pkg_sym_id, wire.namespace(), wire.name().as_str()),
            false,
        ),
        FuncKey::Method { class, name } => {
            let (_, td) = program.type_def(*class);
            (
                mangle_rust_method(&pkg_sym_id, &td.namespace, td.name.as_str(), name.as_str()),
                matches!(&td.decl, LocalTypeDecl::Class(cls) if cls.rust.is_some()),
            )
        }
        _ => return None,
    };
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

    let is_stdlib = matches!(program.package(*pkg_idx).kind, PackageKind::Language(_));
    Some(Bep092RustFnSpec {
        fid,
        symbol_name,
        abi: RustCallAbi::of(
            rust_meta,
            lf.body.signature.as_ref(),
            is_rust_class_method,
            is_stdlib,
        ),
    })
}

#[cfg(test)]
mod tests {
    use baml_base::{ClaimedIdentity, LangPackage, Name, RustDirectives};
    use baml_bcu::{
        BcuMeta, LocalClassDecl, LocalEnumDecl, LocalEnumVariant, LocalFunc, LocalTypeDef,
        PackageInterface,
        mir::{BasicBlock, BlockId, BuiltinKind, LocalDecl, RuntimeSignature, RustFnMeta},
    };
    use baml_mir_linker::{LinkedPackage, PackageIdx};
    use baml_type::{CallLayout, ClassCrossing, WireName, wire::Digest};

    use super::*;

    fn test_mir_fn(
        arity: usize,
        kind: MirFunctionKind,
        signature: Option<RuntimeSignature>,
        origin: FunctionOrigin,
    ) -> MirFunction {
        MirFunction {
            arity,
            span: None,
            kind,
            lambdas: Vec::new(),
            synthetic: None,
            scoped_type_params: Vec::new(),
            layout: CallLayout::positional(arity),
            signature,
            origin,
            body_meta: None,
            trace_passthrough: false,
            has_trace_hook: false,
            inline_scopes: Vec::new(),
        }
    }

    fn test_caller_func(name: &str, callee: FuncId, local_ty: RuntimeTy) -> LocalFunc {
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.terminator = Some(Terminator::Call {
            has_trace: false,
            callee: Operand::Constant(Constant::Function(callee)),
            args: Vec::new(),
            ntypeargs: 0,
            destination: Place::Local(Local(0)),
            target: BlockId(1),
            unwind: None,
        });
        let mut bb1 = BasicBlock::new(BlockId(1));
        bb1.terminator = Some(Terminator::Return);
        let body = MirFunctionBody {
            blocks: vec![bb0, bb1],
            entry: BlockId(0),
            locals: vec![LocalDecl {
                name: None,
                ty: local_ty,
                span: None,
                scope_span: None,
                is_captured: false,
                maybe_omitted: false,
                checked_unknown: false,
            }],
            captures: Vec::new(),
        };
        LocalFunc {
            key: FuncKey::Free(WireName::own(Vec::new(), Name::new(name))),
            file: None,
            body: test_mir_fn(
                0,
                MirFunctionKind::Bytecode(body),
                None,
                FunctionOrigin::UserDefined,
            ),
            tags: Vec::new(),
        }
    }

    fn test_builtin_func(
        name: &str,
        arity: usize,
        native_key: Option<&str>,
        rust: Option<RustFnMeta>,
        signature: Option<RuntimeSignature>,
        origin: FunctionOrigin,
    ) -> LocalFunc {
        LocalFunc {
            key: FuncKey::Free(WireName::own(Vec::new(), Name::new(name))),
            file: None,
            body: test_mir_fn(
                arity,
                MirFunctionKind::Builtin {
                    kind: BuiltinKind::Vm,
                    native_key__vm_only: native_key.map(str::to_string),
                    rust,
                },
                signature,
                origin,
            ),
            tags: Vec::new(),
        }
    }

    fn test_int_sig(params: &[&str]) -> RuntimeSignature {
        RuntimeSignature {
            param_names: params.iter().map(|s| (*s).to_string()).collect(),
            param_types: vec![TyTemplate::Int; params.len()],
            param_has_default: vec![false; params.len()],
            return_type: TyTemplate::Int,
            throws_type: TyTemplate::Never,
            docstring: None,
            display_type_params: Vec::new(),
            type_param_names: Vec::new(),
            generic_param_bounds: Vec::new(),
            display_param_types: vec!["int".to_string(); params.len()],
            display_return_type: "int".to_string(),
        }
    }

    fn test_empty_class(name: &str) -> LocalTypeDef {
        LocalTypeDef {
            namespace: Vec::new(),
            name: Name::new(name),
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
                tags: Vec::new(),
            }),
        }
    }

    fn test_pkg(
        idx: u32,
        name: &str,
        kind: PackageKind,
        type_def_range: std::ops::Range<u32>,
        func_range: std::ops::Range<u32>,
    ) -> LinkedPackage {
        LinkedPackage {
            idx: PackageIdx::new(idx),
            display_name: Name::new(name),
            kind,
            edges: Vec::new(),
            symbol_suffix: None,
            rust_digest: Default::default(),
            claimed_version: None,
            meta_digest: Digest::default(),
            module_digest: Digest::default(),
            meta: BcuMeta {
                claimed: ClaimedIdentity::default(),
                compiler_version: String::new(),
                dependencies: baml_type::wire::Dependencies::default(),
                rows: PackageInterface::default(),
                inline_mir: baml_bcu::InlineMirSection::default(),
                quote_files: Vec::new(),
            },
            file_range: 0..0,
            type_def_range,
            global_range: 0..0,
            func_range,
            global_init_order: Vec::new(),
            init_func: None,
            test_init: None,
        }
    }

    fn test_program(
        packages: Vec<LinkedPackage>,
        type_defs: Vec<(PackageIdx, LocalTypeDef)>,
        funcs: Vec<(PackageIdx, LocalFunc)>,
    ) -> LinkedMirProgram {
        LinkedMirProgram {
            packages,
            init_order: Vec::new(),
            root_package: PackageIdx::new(0),
            files: Vec::new(),
            type_defs,
            globals: Vec::new(),
            funcs,
            impl_rules: Vec::new(),
            well_known_types: Vec::new(),
            has_stub_packages: false,
        }
    }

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
    fn float_literal_type_keys_parse_or_fall_back_to_nan() {
        let key = |s: &str| {
            template_to_type_key(&TyTemplate::Literal(
                Literal::Float(s.to_owned()),
                baml_type::Freshness::Regular,
            ))
        };
        assert_eq!(key("1.5"), TypeKey::LiteralFloat(1.5f64.to_bits()));
        assert_eq!(key("1_000.0"), TypeKey::LiteralFloat(f64::NAN.to_bits()));
    }

    #[test]
    fn reflect_call_any_is_native_intrinsic_not_unimplemented() {
        let make_program = |rust_meta: Option<RustFnMeta>| {
            test_program(
                vec![
                    test_pkg(0, "user", PackageKind::Ordinary, 0..0, 0..1),
                    test_pkg(
                        1,
                        "reflect",
                        PackageKind::Language(LangPackage::Reflect),
                        0..1,
                        1..2,
                    ),
                ],
                vec![(PackageIdx::new(1), test_empty_class("Type"))],
                vec![
                    (
                        PackageIdx::new(0),
                        test_caller_func("main", FuncId::new(1), RuntimeTy::Null),
                    ),
                    (
                        PackageIdx::new(1),
                        test_builtin_func(
                            "call_any",
                            2,
                            Some("reflect.call_any"),
                            rust_meta,
                            // A return type nothing else in the program names.
                            Some(RuntimeSignature {
                                return_type: TyTemplate::Bigint,
                                display_return_type: String::new(),
                                ..test_int_sig(&[])
                            }),
                            FunctionOrigin::Builtin,
                        ),
                    ),
                ],
            )
        };

        // `reflect.call_any` declared as `rust function` (MirFunctionKind::Builtin { rust: Some(..) })
        // and with `rust: None` metadata is never unimplemented.
        let call_any = FuncId::new(1);
        for rust_meta in [
            Some(RustFnMeta {
                crate_name: None,
                directives: RustDirectives::default(),
            }),
            None,
        ] {
            let is_rust_fn = rust_meta.is_some();
            let program = make_program(rust_meta);
            assert_eq!(
                classify_builtin(&program, call_any, ReachOptions::default()),
                Bep092Dispatch::NativeIntrinsic
            );
            let reach = analyze(&program, &CompileRoots::root_package(&program));
            assert!(
                matches!(
                    reach.builtins.get(&call_any),
                    Some(BuiltinCallee::NativeIntrinsic)
                ),
                "reflect.call_any must not be registered as an unimplemented native builtin"
            );
            assert!(!reach.raw_bytes.contains(&b"reflect.call_any".to_vec()));
            assert!(
                reach.types.contains(&TypeDefId::new(0)),
                "reflect.call_any must seed reflect package types"
            );
            assert_eq!(
                reach.static_types.get(&TypeKey::Bigint).is_some(),
                is_rust_fn,
                "only a `rust function` call_any registers its signature types"
            );
        }
    }

    #[test]
    fn macros_are_kept_only_for_code_that_is_compiled_at_run_time() {
        let user = PackageIdx::new(0);
        let reflect = PackageIdx::new(1);
        let package_method = |name: &str| {
            let rust = Some(RustFnMeta {
                crate_name: None,
                directives: RustDirectives::default(),
            });
            let signature = Some(test_int_sig(&[]));
            let mut func =
                test_builtin_func(name, 0, None, rust, signature, FunctionOrigin::Builtin);
            func.key = FuncKey::Method {
                class: TypeDefId::new(0),
                name: Name::new(name),
            };
            (reflect, func)
        };
        let calls = |name: &str, callee: u32| {
            let func = test_caller_func(name, FuncId::new(callee), RuntimeTy::Int);
            (user, func)
        };
        let mut made = calls("made", 3);
        made.1.body.origin = FunctionOrigin::Macro;
        let program = test_program(
            vec![
                test_pkg(0, "user", PackageKind::Ordinary, 0..0, 0..3),
                test_pkg(
                    1,
                    "reflect",
                    PackageKind::Language(LangPackage::Reflect),
                    0..1,
                    3..5,
                ),
            ],
            vec![(reflect, test_empty_class("Package"))],
            vec![
                calls("lists", 3),
                calls("compiles", 4),
                made,
                package_method("root"),
                package_method("_compile"),
            ],
        );
        let has_macro = |funcs: &[u32], runtime_compile_natives: bool| {
            let roots = CompileRoots {
                funcs: funcs.iter().copied().map(FuncId::new).collect(),
                ..CompileRoots::default()
            };
            let options = ReachOptions {
                open_world: false,
                runtime_compile_natives,
            };
            let reach = analyze_with(&program, &roots, options);
            reach.raw_func_values.contains(&FuncId::new(2))
        };
        assert!(has_macro(&[0, 1], true));
        assert!(has_macro(&[1, 0], true));
        assert!(!has_macro(&[0, 1], false));
    }

    #[test]
    fn user_rust_crate_targets_guard_io_runtime_and_seed_local_types() {
        // User package declaring a `rust "std_fs"` function (same name as a stdlib IO
        // crate!) plus an unreferenced local Class and Enum.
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
                    tags: Vec::new(),
                }],
                description: None,
                alias: None,
                docstring: None,
                tags: Vec::new(),
            }),
        };

        let program = test_program(
            vec![test_pkg(0, "my_app", PackageKind::Ordinary, 0..2, 0..2)],
            vec![
                (PackageIdx::new(0), test_empty_class("LocalModel")),
                (PackageIdx::new(0), local_enum),
            ],
            vec![
                (
                    PackageIdx::new(0),
                    test_caller_func("entry", FuncId::new(1), RuntimeTy::Int),
                ),
                (
                    PackageIdx::new(0),
                    test_builtin_func(
                        "ext_call",
                        0,
                        None,
                        Some(RustFnMeta {
                            crate_name: Some(Name::new("std_fs")),
                            directives: RustDirectives::NONE,
                        }),
                        Some(test_int_sig(&[])),
                        FunctionOrigin::UserDefined,
                    ),
                ),
            ],
        );

        // Compile only `entry` (not `roots.types`) to prove `seed_rust_crate_types`
        // seeds both `LocalModel` and `LocalStatus`.
        let roots = CompileRoots {
            funcs: vec![FuncId::new(0)],
            types: Vec::new(),
            globals: Vec::new(),
        };
        let reach = analyze(&program, &roots);

        assert!(
            !reach.needs_io_runtime(),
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
                package: PackageIdx(0),
                crate_name: "std_fs".to_string(),
            }]
        );
        assert!(reach.types.contains(&TypeDefId::new(0)));
        assert!(reach.types.contains(&TypeDefId::new(1)));
        let rust_fns: Vec<_> = reach.rust_fns().collect();
        assert_eq!(
            rust_fns.len(),
            1,
            "expected one reachable BEP-092 user rust fn"
        );
        assert_eq!(
            rust_fns[0].abi,
            RustCallAbi::BareScalar {
                params: Vec::new(),
                ret: Some(ScalarAbi::Int),
                catch_unwind: true,
            },
            "user sync scalar rust fn must use unwind-safe BareScalar"
        );
    }

    #[test]
    fn format_baml_fn_symbol_respects_package_boundary() {
        assert_eq!(
            format_baml_fn_symbol(1, "", "app", "apple", false),
            "__baml_fn_1__app__apple"
        );
        assert_eq!(
            format_baml_fn_symbol(2, "", "app", "app.$init", true),
            "__baml_fn_2__app__init"
        );
        assert_eq!(
            format_baml_fn_symbol(3, "_value", "app", "apple", false),
            "__baml_fn_3_value__app__apple"
        );
        assert_eq!(
            format_baml_fn_symbol(4, "_lam_0", "app", "apple", false),
            "__baml_fn_4_lam_0__app__apple"
        );
        assert_eq!(
            format_baml_fn_symbol(5, "", "app", "app", false),
            "__baml_fn_5__app__app"
        );
        // Relative namespace matching package name must keep package prefix.
        assert_eq!(
            format_baml_fn_symbol(6, "", "app", "app.foo", false),
            "__baml_fn_6__app__app__foo"
        );
        assert_eq!(
            format_baml_fn_qualified_name("app", "app.foo", false),
            "app::app::foo"
        );
        assert_eq!(
            format_baml_fn_qualified_name("app", "app.$init", true),
            "app::$init"
        );
    }

    #[test]
    fn active_func_mask_marks_only_reachable_functions() {
        let leaf = |name: &str| {
            let mut f = test_caller_func(name, FuncId::new(0), RuntimeTy::Int);
            if let MirFunctionKind::Bytecode(body) = &mut f.body.kind {
                body.blocks.truncate(1);
                body.blocks[0].terminator = Some(Terminator::Return);
            }
            f
        };
        let program = test_program(
            vec![test_pkg(0, "app", PackageKind::Ordinary, 0..0, 0..3)],
            Vec::new(),
            vec![
                (PackageIdx::new(0), leaf("leaf")),
                (
                    PackageIdx::new(0),
                    test_caller_func("main", FuncId::new(0), RuntimeTy::Int),
                ),
                (PackageIdx::new(0), leaf("dead")),
            ],
        );
        let roots = CompileRoots {
            funcs: vec![FuncId::new(1)],
            types: Vec::new(),
            globals: Vec::new(),
        };
        let reach = analyze(&program, &roots);
        assert_eq!(
            reach.active_func_mask(program.funcs.len()),
            vec![true, true, false]
        );
    }

    #[test]
    fn single_crate_lang_package_defaults_bare_rust_items_to_std_crate() {
        let mut parse_cache = test_empty_class("_ParseCache");
        if let LocalTypeDecl::Class(cls) = &mut parse_cache.decl {
            cls.rust = Some(baml_bcu::RustClassMeta { crate_name: None });
        }

        let bare_rust = || {
            Some(RustFnMeta {
                crate_name: None,
                directives: RustDirectives::NONE,
            })
        };
        let mut method_fn = test_builtin_func(
            "_parse_final",
            1,
            Some("sap._ParseCache._parse_final"),
            bare_rust(),
            Some(test_int_sig(&[])),
            FunctionOrigin::Builtin,
        );
        method_fn.key = FuncKey::Method {
            class: TypeDefId::new(0),
            name: Name::new("_parse_final"),
        };

        let program = test_program(
            vec![
                test_pkg(0, "app", PackageKind::Ordinary, 0..0, 0..1),
                test_pkg(
                    1,
                    "sap",
                    PackageKind::Language(LangPackage::Sap),
                    0..1,
                    1..4,
                ),
                test_pkg(
                    2,
                    "baml",
                    PackageKind::Language(LangPackage::Baml),
                    1..1,
                    4..5,
                ),
                test_pkg(
                    3,
                    "trace",
                    PackageKind::Language(LangPackage::Trace),
                    1..1,
                    5..6,
                ),
            ],
            vec![(PackageIdx::new(1), parse_cache)],
            vec![
                (
                    PackageIdx::new(0),
                    test_caller_func("main", FuncId::new(1), RuntimeTy::Int),
                ),
                // FuncId(1): bare free `rust function` in `sap` -> `std_sap`.
                (
                    PackageIdx::new(1),
                    test_builtin_func(
                        "coerce",
                        0,
                        Some("sap.coerce"),
                        bare_rust(),
                        Some(test_int_sig(&[])),
                        FunctionOrigin::Builtin,
                    ),
                ),
                // FuncId(2): bare method on bare `rust class` in `sap` -> `std_sap`.
                (PackageIdx::new(1), method_fn),
                // FuncId(3): explicit `rust "baml_runtime"` in `sap` stays NotBep092.
                (
                    PackageIdx::new(1),
                    test_builtin_func(
                        "_rt_only",
                        0,
                        Some("sap._rt_only"),
                        Some(RustFnMeta {
                            crate_name: Some(Name::new("baml_runtime")),
                            directives: RustDirectives::NONE,
                        }),
                        Some(test_int_sig(&[])),
                        FunctionOrigin::Builtin,
                    ),
                ),
                // FuncId(4): bare `rust function` in `baml` stays NotBep092.
                (
                    PackageIdx::new(2),
                    test_builtin_func(
                        "untagged",
                        0,
                        Some("baml.untagged"),
                        bare_rust(),
                        Some(test_int_sig(&[])),
                        FunctionOrigin::Builtin,
                    ),
                ),
                // FuncId(5): bare `rust function` in `trace` dispatches to no-op RuntimeBuiltin.
                (
                    PackageIdx::new(3),
                    test_builtin_func(
                        "current_span_id",
                        0,
                        Some("trace.current_span_id"),
                        bare_rust(),
                        Some(test_int_sig(&[])),
                        FunctionOrigin::Builtin,
                    ),
                ),
            ],
        );

        assert_eq!(
            classify_builtin(&program, FuncId::new(1), ReachOptions::default()),
            Bep092Dispatch::ExternalCrate("std_sap")
        );
        assert_eq!(
            classify_builtin(&program, FuncId::new(2), ReachOptions::default()),
            Bep092Dispatch::ExternalCrate("std_sap")
        );
        assert_eq!(
            classify_builtin(&program, FuncId::new(3), ReachOptions::default()),
            Bep092Dispatch::NotBep092
        );
        assert_eq!(
            classify_builtin(&program, FuncId::new(4), ReachOptions::default()),
            Bep092Dispatch::NotBep092
        );
        assert_eq!(
            classify_builtin(&program, FuncId::new(5), ReachOptions::default()),
            Bep092Dispatch::RuntimeBuiltin
        );

        let roots = CompileRoots {
            funcs: vec![FuncId::new(0)],
            types: Vec::new(),
            globals: Vec::new(),
        };
        let reach = analyze(&program, &roots);
        assert!(reach.needed_rust_crates.contains("std_sap"));
        assert_eq!(
            reach.needed_rust_crate_targets,
            vec![crate::NeededRustCrate {
                is_stdlib: true,
                package: PackageIdx(1),
                crate_name: "std_sap".to_string(),
            }]
        );
        assert!(
            reach.types.contains(&TypeDefId::new(0)),
            "calling a bare `rust function` in `sap` must seed `sap._ParseCache`"
        );
    }
}
