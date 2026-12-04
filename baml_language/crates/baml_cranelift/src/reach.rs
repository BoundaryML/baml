//! Deterministic reachability analysis, nested lambda flattening, and static
//! literal/type/hook discovery for a [`LinkedMirProgram`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use baml_bcu::{
    FuncId, FuncKey, GlobalId, LocalClassDecl, LocalTypeDecl, TypeDefId,
    mir::{
        AggregateKind, BinOp, Constant, IntrinsicOp, Local, MirFunction, MirFunctionBody,
        MirFunctionKind, Operand, OperandKind, Place, RealizedTy, RuntimeTy, Rvalue, StatementKind,
        SwitchKey, Terminator, TyTemplate, TypeTest,
    },
};
use baml_mir_linker::{LinkedMirProgram, PackageKind};
use baml_type::{Literal, StructuralInterface};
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
    pub to_string: Option<FuncId>,
    pub cleanup: Option<FuncId>,
}

/// Canonical deduplicated key for a static `.rodata` [`bex2_heap_types::TypeObject`].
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
    Interface(TypeDefId, Vec<TypeKey>),
    Array(Box<TypeKey>),
    Map(Box<TypeKey>, Box<TypeKey>),
    Tuple(Vec<TypeKey>),
    Optional(Box<TypeKey>),
    Union(Vec<TypeKey>),
    LiteralInt(i64),
    LiteralBool(bool),
    LiteralString(String),
    LiteralFloat(u64),
    /// A bigint literal type (`5n`), its value in decimal.
    LiteralBigint(String),
    Function,
    Future,
    Unknown,
    /// A declared type the compiled code does not know at run time (a type
    /// parameter, the self-reference of a recursive alias, a resource, a
    /// prompt, an associated type). Emitted as `unknown` with
    /// `TYPE_FLAG_ERASED`, so a library boundary can tell it apart from a
    /// declared `unknown`.
    Erased,
    Never,
    Type,
}

/// Resolved well-known `baml.*` concurrency nominal types (when present in the
/// linked program and reachable).
#[derive(Debug, Clone, Default)]
pub(crate) struct ConcurrencyTypes {
    pub plan_class: Option<TypeDefId>,
    pub cancelled_class: Option<TypeDefId>,
    pub invalid_arg_class: Option<TypeDefId>,
    pub future_state_enum: Option<TypeDefId>,
    pub cancel_token_class: Option<TypeDefId>,
    pub semaphore_class: Option<TypeDefId>,
    pub permit_class: Option<TypeDefId>,
}

/// Resolved well-known `baml.json.*` error classes (`ParseError`, `DecodeError`,
/// `SerializationError`) when present in the linked program and reachable.
#[derive(Debug, Clone, Default)]
#[allow(clippy::struct_field_names)]
pub(crate) struct JsonTypes {
    pub parse_error: Option<TypeDefId>,
    pub decode_error: Option<TypeDefId>,
    pub serialization_error: Option<TypeDefId>,
}

/// Resolved well-known `baml.*` async I/O nominal types (`baml.errors.*`,
/// `baml.fs.File`, `baml.http.Response`, `baml.net.*`, `baml.sys.ProcessOutput`).
#[derive(Debug, Clone, Default)]
pub(crate) struct IoTypes {
    pub io_error: Option<TypeDefId>,
    pub timeout_error: Option<TypeDefId>,
    pub invalid_arg_error: Option<TypeDefId>,
    pub parse_error: Option<TypeDefId>,
    pub fs_file: Option<TypeDefId>,
    pub http_response: Option<TypeDefId>,
    pub net_tcp_stream: Option<TypeDefId>,
    pub net_tcp_listener: Option<TypeDefId>,
    pub sys_process_output: Option<TypeDefId>,
}

/// Returns `true` iff `native_key` is implemented by the optional `bex2_io`
/// (`libbex2_io.a`) direct-poll Tokio archive.
///
/// Pure-compute, `spawn`/`await`, and `baml.sys._sleep` programs NEVER match
/// this predicate and therefore set `NativeObject::needs_io_runtime == false`.
pub(crate) fn is_bex2_io_builtin(native_key: &str) -> bool {
    matches!(
        native_key,
        "baml.fs.open"
            | "baml.fs.read"
            | "baml.fs.write"
            | "baml.fs.write_bytes"
            | "baml.fs.exists"
            | "baml.fs.remove"
            | "baml.fs.size"
            | "baml.fs.mkdir"
            | "baml.fs.remove_dir"
            | "baml.fs.remove_dir_all"
            | "baml.fs.rename"
            | "baml.fs.canonicalize"
            | "baml.fs.File.close"
            | "baml.fs.File.seek_from"
            | "baml.fs.baml.io.Read$for$File.read"
            | "baml.fs.baml.io.Read$for$File.bytes"
            | "baml.fs.baml.io.Write$for$File.write_some"
            | "baml.fs.baml.io.Write$for$File.flush"
            | "baml.http._fetch"
            | "baml.http._send"
            | "baml.http.Response.text"
            | "baml.http.Response.bytes"
            | "baml.http.Response.new"
            | "baml.net.TcpStream._connect"
            | "baml.net.baml.io.Read$for$TcpStream.read"
            | "baml.net.baml.io.Write$for$TcpStream.write_some"
            | "baml.net.TcpStream.close"
            | "baml.net.TcpListener.bind"
            | "baml.net.TcpListener.accept"
            | "baml.net.TcpListener.close"
            | "baml.sys._shell"
            | "baml.sys._run"
            | "baml.sys.pid"
            | "baml.sys.current_dir"
            | "baml.sys.platform"
    )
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
    /// Well-known `baml.json.*` error classes discovered during reachability.
    pub json_types: JsonTypes,
    /// Well-known `baml.*` async I/O types discovered during reachability.
    pub io_types: IoTypes,
    /// `true` iff any reachable function calls a `bex2_io` builtin.
    pub needs_io_runtime: bool,
    /// `baml.errors.HostCallable`, `baml.host.Value` and
    /// `baml.panics.HostContractViolation`, kept (and listed for the library's
    /// `describe`) when an exported signature can carry host functions or host
    /// values: a shared library builds them from host bytes.
    pub host_types: Vec<TypeDefId>,
    /// Custom hooks (`FromJson`, `ToJson`, `Equals`, `ToString`, `cleanup`)
    /// resolved per reachable class.
    pub class_hooks: FxHashMap<TypeDefId, ClassHooks>,
    /// Indices into `program.impl_rules` per reachable interface, sorted.
    pub interface_rules: FxHashMap<TypeDefId, Vec<usize>>,

    /// Package `$init` functions to run in exact `program.init_order`.
    pub init_funcs: Vec<FuncId>,

    /// Sorted deduplicated static string literals (`StringObject` in `.rodata`).
    pub strings: Vec<String>,
    pub string_map: FxHashMap<String, usize>,

    /// Sorted deduplicated static [`TypeObject`] keys.
    pub static_types: Vec<TypeKey>,
    pub static_type_map: FxHashMap<TypeKey, usize>,
}

impl ReachableSet {
    pub(crate) fn string_index(&self, s: &str) -> usize {
        self.string_map[s]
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

/// Static runtime panic messages always interned in `.rodata` so compiled
/// panic traps pass real non-empty `(ptr, len)` slices to `baml_rt_panic`.
pub(crate) const RUNTIME_PANIC_DIV_BY_ZERO: &str = "DivisionByZero: integer division by zero";
pub(crate) const RUNTIME_PANIC_NEG_SHIFT: &str = "InvalidShift: negative shift count";
pub(crate) const RUNTIME_PANIC_TUPLE_OOB: &str = "IndexOutOfBounds: tuple index out of bounds";

/// Computes the deterministic reachable closure of `program` from `roots`.
pub(crate) fn analyze(program: &LinkedMirProgram, roots: &CompileRoots) -> ReachableSet {
    let mut state = ReachState::new(program);

    // Always include `Unknown` so structural fallback rules and untyped containers have a descriptor.
    state.register_type_key(&TypeKey::Unknown);

    // Always intern built-in runtime panic strings.
    state.register_string(RUNTIME_PANIC_DIV_BY_ZERO);
    state.register_string(RUNTIME_PANIC_NEG_SHIFT);
    state.register_string(RUNTIME_PANIC_TUPLE_OOB);

    // 1. Seed from explicit compile roots.
    for &fid in &roots.funcs {
        state.enqueue_func(fid);
        state.mark_needs_trampoline_top(fid);
        // Seed signature types of every exported root function.
        let (_, lf) = program.func(fid);
        if let Some(sig) = &lf.body.signature {
            for pty in &sig.param_types {
                state.visit_ty_template(pty);
                state.visit_fn_sig_types(pty);
            }
            state.visit_ty_template(&sig.return_type);
            state.visit_fn_sig_types(&sig.return_type);
            state.visit_ty_template(&sig.throws_type);
        }
    }
    for &tid in &roots.types {
        state.enqueue_type(tid);
    }
    for &gid in &roots.globals {
        state.enqueue_global(gid);
    }

    // A shared library builds `baml.errors.HostCallable` (from a host error),
    // `baml.host.Value` (from a host value) and reports
    // `baml.panics.HostContractViolation` (a host reply it cannot accept)
    // wherever a host function or a host value can enter: keep them when an
    // exported signature has a function type, `unknown` or `baml.host.Value`.
    let mut host_types = Vec::new();
    let candidates = discover_host_boundary_types(program);
    let host_value = candidates
        .iter()
        .find(|(n, _)| *n == "Value")
        .map(|(_, t)| *t);
    let needs = roots.funcs.iter().any(|&fid| {
        let (_, lf) = program.func(fid);
        lf.body.signature.as_ref().is_some_and(|sig| {
            sig.param_types
                .iter()
                .chain(std::iter::once(&sig.return_type))
                .any(|t| {
                    let key = template_to_type_key(program, t);
                    carries_host_values(program, &key, host_value, &mut BTreeSet::new())
                })
        })
    });
    if needs {
        for (_, tid) in candidates {
            state.register_type_key(&TypeKey::Class(tid, Vec::new()));
            host_types.push(tid);
        }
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

    // 4. Finalize deterministic sorted tables.
    let mut set = state.finish(init_funcs);
    set.host_types = host_types;
    set
}

/// `baml.errors.HostCallable`, `baml.host.Value` and every `baml.panics`
/// class, when the program has them (by name).
fn discover_host_boundary_types(program: &LinkedMirProgram) -> Vec<(&'static str, TypeDefId)> {
    let mut found = Vec::new();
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
                (["errors"], "HostCallable") => found.push(("HostCallable", tid)),
                (["host"], "Value") => found.push(("Value", tid)),
                // Every panic class: a host function can answer with any of
                // them (a panic reply), and the library reports
                // `HostContractViolation` itself.
                (["panics"], _) if matches!(td.decl, LocalTypeDecl::Class(_)) => {
                    found.push(("panic", tid));
                }
                _ => {}
            }
        }
    }
    found
}

/// Whether a value of type `key` can hold a host function or a host value:
/// it mentions a function type, `unknown` or `baml.host.Value`, also through
/// the fields of the classes it names.
fn carries_host_values(
    program: &LinkedMirProgram,
    key: &TypeKey,
    host_value: Option<TypeDefId>,
    seen: &mut BTreeSet<TypeDefId>,
) -> bool {
    match key {
        TypeKey::Function | TypeKey::Unknown => true,
        TypeKey::Class(tid, args) => {
            if Some(*tid) == host_value {
                return true;
            }
            if args
                .iter()
                .any(|a| carries_host_values(program, a, host_value, seen))
            {
                return true;
            }
            if !seen.insert(*tid) {
                return false;
            }
            let LocalTypeDecl::Class(class) = &program.type_def(*tid).1.decl else {
                return false;
            };
            class.fields.iter().any(|f| {
                let fk = runtime_ty_to_type_key(program, &f.ty);
                carries_host_values(program, &fk, host_value, seen)
            })
        }
        TypeKey::Interface(_, items) | TypeKey::Tuple(items) | TypeKey::Union(items) => items
            .iter()
            .any(|i| carries_host_values(program, i, host_value, seen)),
        TypeKey::Array(inner) | TypeKey::Optional(inner) => {
            carries_host_values(program, inner, host_value, seen)
        }
        TypeKey::Map(k, v) => {
            carries_host_values(program, k, host_value, seen)
                || carries_host_values(program, v, host_value, seen)
        }
        _ => false,
    }
}

/// Converts a [`TyTemplate`] into its canonical [`TypeKey`].
pub(crate) fn template_to_type_key(program: &LinkedMirProgram, ty: &TyTemplate) -> TypeKey {
    let mut visiting = FxHashSet::default();
    template_to_type_key_inner(program, ty, &mut visiting)
}

/// Converts a [`RuntimeTy`] into its canonical [`TypeKey`].
pub(crate) fn runtime_ty_to_type_key(program: &LinkedMirProgram, ty: &RuntimeTy) -> TypeKey {
    let mut visiting = FxHashSet::default();
    runtime_ty_to_type_key_inner(program, ty, &mut visiting)
}

/// Converts a [`RealizedTy`] into its canonical [`TypeKey`].
pub(crate) fn realized_ty_to_type_key(program: &LinkedMirProgram, ty: &RealizedTy) -> TypeKey {
    let mut visiting = FxHashSet::default();
    realized_ty_to_type_key_inner(program, ty, &mut visiting)
}

/// Builds the canonical key of the union of `members`.
///
/// The type checker treats `(int | string)? | bool`, `(int | string | bool)?` and
/// `int | string | bool | null` as the same type, so they must get the same key (and
/// so the same static type object). Every `Optional` and `Union` found in a member, at
/// any depth, is spliced into one flat member list (depth first, declaration order),
/// null is hoisted out, and duplicates are dropped keeping the first occurrence. The
/// result is one of `Never`, `Null`, a single type, `Optional(single type)`,
/// `Union[2+ members]` or `Optional(Union[2+ members])`, where no union member is
/// `Null`, `Optional` or `Union`.
///
/// Keeping the first occurrence preserves first-match order for the runtime, which
/// tests and decodes union members in order.
fn normalize_union_keys(members: Vec<TypeKey>) -> TypeKey {
    fn splice(m: TypeKey, has_null: &mut bool, out: &mut Vec<TypeKey>) {
        match m {
            TypeKey::Null => *has_null = true,
            TypeKey::Optional(inner) => {
                *has_null = true;
                splice(*inner, has_null, out);
            }
            TypeKey::Union(sub) => {
                for s in sub {
                    splice(s, has_null, out);
                }
            }
            other => {
                if !out.contains(&other) {
                    out.push(other);
                }
            }
        }
    }

    let mut has_null = false;
    let mut flat = Vec::with_capacity(members.len());
    for m in members {
        splice(m, &mut has_null, &mut flat);
    }
    let single = match flat.len() {
        0 => None,
        1 => flat.pop(),
        _ => Some(TypeKey::Union(flat)),
    };
    match (has_null, single) {
        (false, None) => TypeKey::Never,
        (true, None) => TypeKey::Null,
        (false, Some(ty)) => ty,
        (true, Some(ty)) => TypeKey::Optional(Box::new(ty)),
    }
}

/// Returns `true` if `ty` contains any unresolved runtime generic parameter
/// reference (`TyTemplate::TypeArgRef` or `TyTemplate::AssociatedTypeProjection`).
#[allow(dead_code)]
pub(crate) fn template_contains_type_arg_ref(ty: &TyTemplate) -> bool {
    match ty {
        TyTemplate::TypeArgRef(_) | TyTemplate::AssociatedTypeProjection { .. } => true,
        TyTemplate::Class(_, args) | TyTemplate::Interface(_, args, _) => {
            args.iter().any(template_contains_type_arg_ref)
        }
        TyTemplate::List(inner) => template_contains_type_arg_ref(inner),
        TyTemplate::Map { key, value } => {
            template_contains_type_arg_ref(key) || template_contains_type_arg_ref(value)
        }
        TyTemplate::Tuple(elems) | TyTemplate::Union(elems) => {
            elems.iter().any(template_contains_type_arg_ref)
        }
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => {
            params.iter().any(|p| template_contains_type_arg_ref(&p.ty))
                || template_contains_type_arg_ref(ret)
                || template_contains_type_arg_ref(throws)
        }
        TyTemplate::Future(ok, err) => {
            template_contains_type_arg_ref(ok) || template_contains_type_arg_ref(err)
        }
        TyTemplate::Null
        | TyTemplate::Bool
        | TyTemplate::Int
        | TyTemplate::Float
        | TyTemplate::String
        | TyTemplate::Uint8Array
        | TyTemplate::Bigint
        | TyTemplate::Enum(_)
        | TyTemplate::EnumVariant(_, _)
        | TyTemplate::Literal(_, _)
        | TyTemplate::Never
        | TyTemplate::Type
        | TyTemplate::TypeAlias(_)
        | TyTemplate::Resource
        | TyTemplate::PromptAst
        | TyTemplate::Unknown => false,
    }
}

fn max_type_arg_slot_in_template(ty: &TyTemplate) -> usize {
    match ty {
        TyTemplate::TypeArgRef(slot) => (*slot as usize) + 1,
        TyTemplate::Class(_, args) | TyTemplate::Interface(_, args, _) => args
            .iter()
            .map(max_type_arg_slot_in_template)
            .max()
            .unwrap_or(0),
        TyTemplate::List(inner) => max_type_arg_slot_in_template(inner),
        TyTemplate::Map { key, value } => {
            max_type_arg_slot_in_template(key).max(max_type_arg_slot_in_template(value))
        }
        TyTemplate::Tuple(elems) | TyTemplate::Union(elems) => elems
            .iter()
            .map(max_type_arg_slot_in_template)
            .max()
            .unwrap_or(0),
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => params
            .iter()
            .map(|p| max_type_arg_slot_in_template(&p.ty))
            .max()
            .unwrap_or(0)
            .max(max_type_arg_slot_in_template(ret))
            .max(max_type_arg_slot_in_template(throws)),
        TyTemplate::Future(ok, err) => {
            max_type_arg_slot_in_template(ok).max(max_type_arg_slot_in_template(err))
        }
        _ => 0,
    }
}

fn body_max_type_arg_slots(body: &MirFunctionBody) -> usize {
    let mut max_slots = 0usize;
    for bb in &body.blocks {
        for stmt in &bb.statements {
            match &stmt.kind {
                StatementKind::Intrinsic {
                    op: baml_bcu::mir::IntrinsicOp::BindType(slot),
                    ..
                } => {
                    max_slots = max_slots.max((*slot as usize) + 1);
                }
                StatementKind::Assign { value, .. } => match value {
                    Rvalue::LoadType { template: t, .. } | Rvalue::Array(t, _) => {
                        max_slots = max_slots.max(max_type_arg_slot_in_template(t));
                    }
                    Rvalue::Map(k, v, _) => {
                        max_slots = max_slots
                            .max(max_type_arg_slot_in_template(k))
                            .max(max_type_arg_slot_in_template(v));
                    }
                    Rvalue::Aggregate {
                        kind:
                            AggregateKind::Class {
                                type_arg_templates, ..
                            },
                        ..
                    }
                    | Rvalue::MakeClosure {
                        type_arg_templates, ..
                    }
                    | Rvalue::MakeGenericFunction {
                        type_arg_templates, ..
                    }
                    | Rvalue::MakeGenericFunctionFromValue {
                        type_arg_templates, ..
                    } => {
                        for t in type_arg_templates {
                            max_slots = max_slots.max(max_type_arg_slot_in_template(t));
                        }
                    }
                    Rvalue::IsType { test, .. } => match test {
                        TypeTest::Template(t) => {
                            max_slots = max_slots.max(max_type_arg_slot_in_template(t));
                        }
                        TypeTest::Class { args, .. } => {
                            for a in args {
                                max_slots = max_slots.max(max_type_arg_slot_in_template(a));
                            }
                        }
                        TypeTest::Enum(_) => {}
                    },
                    _ => {}
                },
                _ => {}
            }
        }
        if let Some(Terminator::NarrowBind { test, .. }) = &bb.terminator {
            match test {
                TypeTest::Template(t) => {
                    max_slots = max_slots.max(max_type_arg_slot_in_template(t));
                }
                TypeTest::Class { args, .. } => {
                    for a in args {
                        max_slots = max_slots.max(max_type_arg_slot_in_template(a));
                    }
                }
                TypeTest::Enum(_) => {}
            }
        }
    }
    max_slots
}

fn literal_to_type_key(lit: &Literal) -> TypeKey {
    match lit {
        Literal::Int(n) => TypeKey::LiteralInt(*n),
        Literal::Bool(b) => TypeKey::LiteralBool(*b),
        Literal::String(s) => TypeKey::LiteralString(s.clone()),
        Literal::Float(s) => {
            let f = s.parse::<f64>().unwrap_or(0.0);
            TypeKey::LiteralFloat(f.to_bits())
        }
        Literal::Bigint(n) => TypeKey::LiteralBigint(n.to_string()),
    }
}

fn template_to_type_key_inner(
    program: &LinkedMirProgram,
    ty: &TyTemplate,
    visiting: &mut FxHashSet<TypeDefId>,
) -> TypeKey {
    match ty {
        TyTemplate::Null => TypeKey::Null,
        TyTemplate::Bool => TypeKey::Bool,
        TyTemplate::Int => TypeKey::Int,
        TyTemplate::Float => TypeKey::Float,
        TyTemplate::String => TypeKey::String,
        TyTemplate::Uint8Array => TypeKey::Bytes,
        TyTemplate::Bigint => TypeKey::Bigint,
        TyTemplate::Class(id, args) => TypeKey::Class(
            *id,
            args.iter()
                .map(|a| template_to_type_key_inner(program, a, visiting))
                .collect(),
        ),
        TyTemplate::Enum(id) | TyTemplate::EnumVariant(id, _) => TypeKey::Enum(*id),
        TyTemplate::Interface(id, args, _) => TypeKey::Interface(
            *id,
            args.iter()
                .map(|a| template_to_type_key_inner(program, a, visiting))
                .collect(),
        ),
        TyTemplate::List(inner) => TypeKey::Array(Box::new(template_to_type_key_inner(
            program, inner, visiting,
        ))),
        TyTemplate::Map { key, value } => TypeKey::Map(
            Box::new(template_to_type_key_inner(program, key, visiting)),
            Box::new(template_to_type_key_inner(program, value, visiting)),
        ),
        TyTemplate::Tuple(elems) => TypeKey::Tuple(
            elems
                .iter()
                .map(|e| template_to_type_key_inner(program, e, visiting))
                .collect(),
        ),
        TyTemplate::Union(members) => normalize_union_keys(
            members
                .iter()
                .map(|m| template_to_type_key_inner(program, m, visiting))
                .collect(),
        ),
        TyTemplate::Literal(lit, _) => literal_to_type_key(lit),
        TyTemplate::Function { .. } => TypeKey::Function,
        TyTemplate::Future(_, _) => TypeKey::Future,
        TyTemplate::Never => TypeKey::Never,
        TyTemplate::Type => TypeKey::Type,
        TyTemplate::TypeAlias(id) => {
            if !visiting.insert(*id) {
                return TypeKey::Erased;
            }
            let out = match &program.type_def(*id).1.decl {
                LocalTypeDecl::RecursiveTypeAlias { definition } => {
                    realized_ty_to_type_key_inner(program, definition, visiting)
                }
                _ => TypeKey::Erased,
            };
            visiting.remove(id);
            out
        }
        TyTemplate::TypeArgRef(_)
        | TyTemplate::AssociatedTypeProjection { .. }
        | TyTemplate::Resource
        | TyTemplate::PromptAst => TypeKey::Erased,
        TyTemplate::Unknown => TypeKey::Unknown,
    }
}

fn runtime_ty_to_type_key_inner(
    program: &LinkedMirProgram,
    ty: &RuntimeTy,
    visiting: &mut FxHashSet<TypeDefId>,
) -> TypeKey {
    match ty {
        RuntimeTy::Null => TypeKey::Null,
        RuntimeTy::Bool => TypeKey::Bool,
        RuntimeTy::Int => TypeKey::Int,
        RuntimeTy::Float => TypeKey::Float,
        RuntimeTy::String => TypeKey::String,
        RuntimeTy::Uint8Array => TypeKey::Bytes,
        RuntimeTy::Bigint => TypeKey::Bigint,
        RuntimeTy::Class(id, args) => TypeKey::Class(
            *id,
            args.iter()
                .map(|a| runtime_ty_to_type_key_inner(program, a, visiting))
                .collect(),
        ),
        RuntimeTy::Enum(id) | RuntimeTy::EnumVariant(id, _) => TypeKey::Enum(*id),
        RuntimeTy::Interface(id, args, _) => TypeKey::Interface(
            *id,
            args.iter()
                .map(|a| runtime_ty_to_type_key_inner(program, a, visiting))
                .collect(),
        ),
        RuntimeTy::List(inner) => TypeKey::Array(Box::new(runtime_ty_to_type_key_inner(
            program, inner, visiting,
        ))),
        RuntimeTy::Map { key, value } => TypeKey::Map(
            Box::new(runtime_ty_to_type_key_inner(program, key, visiting)),
            Box::new(runtime_ty_to_type_key_inner(program, value, visiting)),
        ),
        RuntimeTy::Tuple(elems) => TypeKey::Tuple(
            elems
                .iter()
                .map(|e| runtime_ty_to_type_key_inner(program, e, visiting))
                .collect(),
        ),
        RuntimeTy::Union(members) => normalize_union_keys(
            members
                .iter()
                .map(|m| runtime_ty_to_type_key_inner(program, m, visiting))
                .collect(),
        ),
        RuntimeTy::Literal(lit, _) => literal_to_type_key(lit),
        RuntimeTy::Function { .. } => TypeKey::Function,
        RuntimeTy::Future(_, _) => TypeKey::Future,
        RuntimeTy::Never => TypeKey::Never,
        RuntimeTy::Type => TypeKey::Type,
        RuntimeTy::TypeAlias(id) => {
            if !visiting.insert(*id) {
                return TypeKey::Erased;
            }
            let out = match &program.type_def(*id).1.decl {
                LocalTypeDecl::RecursiveTypeAlias { definition } => {
                    realized_ty_to_type_key_inner(program, definition, visiting)
                }
                _ => TypeKey::Erased,
            };
            visiting.remove(id);
            out
        }
        RuntimeTy::TypeVar(_)
        | RuntimeTy::AssociatedTypeProjection { .. }
        | RuntimeTy::Resource
        | RuntimeTy::PromptAst => TypeKey::Erased,
        RuntimeTy::Unknown => TypeKey::Unknown,
    }
}

fn realized_ty_to_type_key_inner(
    program: &LinkedMirProgram,
    ty: &RealizedTy,
    visiting: &mut FxHashSet<TypeDefId>,
) -> TypeKey {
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
            args.iter()
                .map(|a| realized_ty_to_type_key_inner(program, a, visiting))
                .collect(),
        ),
        RealizedTy::Enum(id) | RealizedTy::EnumVariant(id, _) => TypeKey::Enum(*id),
        RealizedTy::Interface(id, args, _) => TypeKey::Interface(
            *id,
            args.iter()
                .map(|a| realized_ty_to_type_key_inner(program, a, visiting))
                .collect(),
        ),
        RealizedTy::List(inner) => TypeKey::Array(Box::new(realized_ty_to_type_key_inner(
            program, inner, visiting,
        ))),
        RealizedTy::Map { key, value } => TypeKey::Map(
            Box::new(realized_ty_to_type_key_inner(program, key, visiting)),
            Box::new(realized_ty_to_type_key_inner(program, value, visiting)),
        ),
        RealizedTy::Tuple(elems) => TypeKey::Tuple(
            elems
                .iter()
                .map(|e| realized_ty_to_type_key_inner(program, e, visiting))
                .collect(),
        ),
        RealizedTy::Union(members) => normalize_union_keys(
            members
                .iter()
                .map(|m| realized_ty_to_type_key_inner(program, m, visiting))
                .collect(),
        ),
        RealizedTy::Literal(lit, _) => literal_to_type_key(lit),
        RealizedTy::Function { .. } => TypeKey::Function,
        RealizedTy::Future(_, _) => TypeKey::Future,
        RealizedTy::Never => TypeKey::Never,
        RealizedTy::Type => TypeKey::Type,
        RealizedTy::TypeAlias(id) => {
            if !visiting.insert(*id) {
                return TypeKey::Erased;
            }
            let out = match &program.type_def(*id).1.decl {
                LocalTypeDecl::RecursiveTypeAlias { definition } => {
                    realized_ty_to_type_key_inner(program, definition, visiting)
                }
                _ => TypeKey::Erased,
            };
            visiting.remove(id);
            out
        }
        RealizedTy::Resource | RealizedTy::PromptAst => TypeKey::Erased,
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
        if let Some((kind, _)) = decl.structural_default {
            return Some(kind);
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
                (["panics"], "Cancelled") => found.cancelled_class = Some(tid),
                (["errors"], "InvalidArgument") => found.invalid_arg_class = Some(tid),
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

fn discover_json_types(program: &LinkedMirProgram) -> JsonTypes {
    let mut found = JsonTypes::default();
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
                (["json"], "ParseError") => found.parse_error = Some(tid),
                (["json"], "DecodeError") => found.decode_error = Some(tid),
                (["json"], "SerializationError") => found.serialization_error = Some(tid),
                _ => {}
            }
        }
    }
    found
}

fn discover_io_types(program: &LinkedMirProgram) -> IoTypes {
    let mut found = IoTypes::default();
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
                (["errors"], "Io") => found.io_error = Some(tid),
                (["errors"], "Timeout") => found.timeout_error = Some(tid),
                (["errors"], "InvalidArgument") => found.invalid_arg_error = Some(tid),
                (["errors"], "ParseError") => found.parse_error = Some(tid),
                (["fs"], "File") => found.fs_file = Some(tid),
                (["http"], "Response") => found.http_response = Some(tid),
                (["net"], "TcpStream") => found.net_tcp_stream = Some(tid),
                (["net"], "TcpListener") => found.net_tcp_listener = Some(tid),
                (["sys"], "ProcessOutput") => found.sys_process_output = Some(tid),
                _ => {}
            }
        }
    }
    found
}

struct ReachState<'a> {
    program: &'a LinkedMirProgram,
    concurrency_types: ConcurrencyTypes,
    json_types: JsonTypes,
    io_types: IoTypes,
    needs_io_runtime: bool,
    seen_funcs: BTreeSet<CompiledFuncKey>,
    trampoline_keys: BTreeSet<CompiledFuncKey>,
    raw_func_values: BTreeSet<FuncId>,
    seen_types: BTreeSet<TypeDefId>,
    seen_globals: BTreeSet<GlobalId>,
    strings: BTreeSet<String>,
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
        let json_types = discover_json_types(program);
        let io_types = discover_io_types(program);
        Self {
            program,
            concurrency_types,
            json_types,
            io_types,
            needs_io_runtime: false,
            seen_funcs: BTreeSet::new(),
            trampoline_keys: BTreeSet::new(),
            raw_func_values: BTreeSet::new(),
            seen_types: BTreeSet::new(),
            seen_globals: BTreeSet::new(),
            strings: BTreeSet::new(),
            static_types: BTreeSet::new(),
            class_hooks: FxHashMap::default(),
            interface_rules: BTreeMap::new(),
            called_iface_methods: FxHashMap::default(),
            func_queue: VecDeque::new(),
            type_queue: VecDeque::new(),
            global_queue: VecDeque::new(),
        }
    }

    fn enqueue_cancelled_class(&mut self) {
        if let Some(tid) = self.concurrency_types.cancelled_class {
            self.enqueue_type(tid);
        }
    }

    fn enqueue_json_error_classes(&mut self) {
        if let Some(tid) = self.json_types.parse_error {
            self.enqueue_type(tid);
        }
        if let Some(tid) = self.json_types.decode_error {
            self.enqueue_type(tid);
        }
        if let Some(tid) = self.json_types.serialization_error {
            self.enqueue_type(tid);
        }
    }

    fn enqueue_func(&mut self, fid: FuncId) {
        let (_, lf) = self.program.func(fid);
        match &lf.body.kind {
            MirFunctionKind::Bytecode(_) => {
                let key = CompiledFuncKey::TopLevel(fid);
                if self.seen_funcs.insert(key.clone()) {
                    self.func_queue.push_back(key);
                }
            }
            MirFunctionKind::Builtin { native_key, .. } => {
                if let Some(key) = native_key.as_deref() {
                    match key {
                        "baml.future.Future.state" => {
                            if let Some(tid) = self.concurrency_types.future_state_enum {
                                self.enqueue_type(tid);
                            }
                        }
                        "baml.spawn.CancelToken.new" | "baml.spawn.CancelToken.any" => {
                            self.enqueue_cancelled_class();
                            if let Some(tid) = self.concurrency_types.cancel_token_class {
                                self.enqueue_type(tid);
                            }
                        }
                        "baml.sync.Semaphore.new" => {
                            self.enqueue_cancelled_class();
                            if let Some(tid) = self.concurrency_types.semaphore_class {
                                self.enqueue_type(tid);
                            }
                            if let Some(tid) = self.concurrency_types.invalid_arg_class {
                                self.enqueue_type(tid);
                            }
                        }
                        "baml.sync._permit" | "baml.sync.Semaphore._admit" => {
                            if let Some(tid) = self.concurrency_types.permit_class {
                                self.enqueue_type(tid);
                            }
                        }
                        "baml.sys._sleep" | "baml.sync._wait" | "baml.sync._wait_permit" => {
                            self.enqueue_cancelled_class();
                        }
                        "baml.json.parse"
                        | "baml.json._decode"
                        | "baml.json._stringify"
                        | "baml.json._from"
                        | "baml.json._to"
                        | "baml._to_json_default"
                        | "baml._from_json_structural_default" => {
                            self.enqueue_json_error_classes();
                        }
                        other if is_bex2_io_builtin(other) => {
                            self.needs_io_runtime = true;
                            self.enqueue_cancelled_class();
                            if let Some(tid) = self.io_types.io_error {
                                self.enqueue_type(tid);
                            }
                            if let Some(tid) = self.io_types.timeout_error {
                                self.enqueue_type(tid);
                            }
                            if let Some(tid) = self.io_types.invalid_arg_error {
                                self.enqueue_type(tid);
                            }
                            if let Some(tid) = self.io_types.parse_error {
                                self.enqueue_type(tid);
                            }
                            match other {
                                "baml.fs.open" => {
                                    if let Some(tid) = self.io_types.fs_file {
                                        self.enqueue_type(tid);
                                    }
                                }
                                "baml.http._fetch"
                                | "baml.http._send"
                                | "baml.http.Response.new" => {
                                    if let Some(tid) = self.io_types.http_response {
                                        self.enqueue_type(tid);
                                    }
                                }
                                "baml.net.TcpStream._connect" | "baml.net.TcpListener.accept" => {
                                    if let Some(tid) = self.io_types.net_tcp_stream {
                                        self.enqueue_type(tid);
                                    }
                                }
                                "baml.net.TcpListener.bind" => {
                                    if let Some(tid) = self.io_types.net_tcp_listener {
                                        self.enqueue_type(tid);
                                    }
                                }
                                "baml.sys._shell" | "baml.sys._run" => {
                                    if let Some(tid) = self.io_types.sys_process_output {
                                        self.enqueue_type(tid);
                                    }
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(loop_fid) = lf.body.loop_form {
                    self.enqueue_func(loop_fid);
                }
            }
        }
    }

    fn enqueue_lambda(&mut self, root: FuncId, path: Vec<usize>) {
        let key = CompiledFuncKey::Lambda { root, path };
        if self.seen_funcs.insert(key.clone()) {
            self.func_queue.push_back(key.clone());
        }
        self.trampoline_keys.insert(key);
    }

    fn mark_needs_trampoline_top(&mut self, fid: FuncId) {
        let (_, lf) = self.program.func(fid);
        if matches!(lf.body.kind, MirFunctionKind::Bytecode(_)) {
            self.trampoline_keys.insert(CompiledFuncKey::TopLevel(fid));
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

    fn register_type_key(&mut self, key: &TypeKey) {
        if !self.static_types.insert(key.clone()) {
            return;
        }
        match key {
            TypeKey::Class(tid, args) | TypeKey::Interface(tid, args) => {
                self.enqueue_type(*tid);
                for a in args {
                    self.register_type_key(a);
                }
            }
            TypeKey::Enum(tid) => {
                self.enqueue_type(*tid);
            }
            TypeKey::Array(inner) | TypeKey::Optional(inner) => {
                self.register_type_key(inner);
            }
            TypeKey::Map(k, v) => {
                self.register_type_key(k);
                self.register_type_key(v);
            }
            TypeKey::Tuple(elems) | TypeKey::Union(elems) => {
                for e in elems {
                    self.register_type_key(e);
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
            | TypeKey::Function
            | TypeKey::Future
            | TypeKey::Unknown
            | TypeKey::Erased
            | TypeKey::Never
            | TypeKey::Type => {}
        }
    }

    fn visit_ty_template(&mut self, ty: &TyTemplate) {
        let key = template_to_type_key(self.program, ty);
        self.register_type_key(&key);
    }

    /// For a function type (a whole parameter or result of an exported
    /// function), the types its `FnSig` points at: its parameters, result and
    /// throws type, so the library can check values against them.
    fn visit_fn_sig_types(&mut self, ty: &TyTemplate) {
        if let TyTemplate::Function {
            params,
            ret,
            throws,
        } = ty
        {
            for p in &**params {
                self.visit_ty_template(&p.ty);
            }
            self.visit_ty_template(ret);
            self.visit_ty_template(throws);
        }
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
                self.register_type_key(&TypeKey::Interface(tid, Vec::new()));
                for f in &iface.fields {
                    self.visit_runtime_ty(&f.ty);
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
            let def_fn = m.default.or(if iface.methods.len() == 1 {
                iface.structural_default.map(|(_, fid)| fid)
            } else {
                None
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
        let mut discovered = Vec::new();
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
            let primary = kind.primary_method();
            if let Some(&(_, fid)) = rule.methods.iter().find(|(n, _)| n.as_str() == primary) {
                discovered.push((kind, fid));
            }
        }

        for (kind, fid) in discovered {
            match kind {
                StructuralInterface::FromJson => {
                    hooks.from_json = Some(fid);
                    self.enqueue_func(fid);
                }
                StructuralInterface::ToJson => {
                    hooks.to_json = Some(fid);
                    self.enqueue_func(fid);
                }
                StructuralInterface::Equals => {
                    hooks.eq = Some(fid);
                    self.enqueue_func(fid);
                }
                StructuralInterface::ToString => {
                    hooks.to_string = Some(fid);
                    self.enqueue_func(fid);
                }
                StructuralInterface::Hash | StructuralInterface::Compare => {}
            }
        }

        if hooks.from_json.is_some()
            || hooks.to_json.is_some()
            || hooks.eq.is_some()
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
        // Register the rule's target type (and class/enum if concrete).
        self.visit_ty_template(&rule.for_ty_pattern);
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

        for block in &body.blocks {
            for stmt in &block.statements {
                match &stmt.kind {
                    StatementKind::Assign { value, .. } => {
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
            Rvalue::MakeBoundMethod { func, receiver, .. } => {
                self.enqueue_func(*func);
                self.mark_needs_trampoline_top(*func);
                self.visit_operand(receiver);
            }
            Rvalue::MakeVirtualBoundMethod {
                iface, receiver, ..
            } => {
                self.enqueue_type(iface.name);
                self.visit_operand(receiver);
            }
            Rvalue::MakeVirtualFunction {
                self_ty,
                iface,
                type_args,
                ..
            } => {
                self.visit_ty_template(self_ty);
                self.enqueue_type(iface.name);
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
                if !bytes.is_empty()
                    && let Ok(s) = std::str::from_utf8(bytes)
                {
                    self.register_string(s);
                }
            }
            Rvalue::TraceHookSettings { .. }
            | Rvalue::IsOmitted(_)
            | Rvalue::Take(_)
            | Rvalue::Discriminant(_)
            | Rvalue::TypeTag(_)
            | Rvalue::Len(_)
            | Rvalue::CurrentPackage => {}
        }
    }

    fn visit_type_test(&mut self, test: &TypeTest) {
        match test {
            TypeTest::Class { class, args } => {
                self.enqueue_type(*class);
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
            Terminator::CallValue { callee, args, .. } => {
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
                self.enqueue_cancelled_class();
                if let Some(tid) = self.concurrency_types.plan_class {
                    self.enqueue_type(tid);
                }
                self.visit_operand(plan);
            }
            Terminator::Await { .. } => {
                self.enqueue_cancelled_class();
            }
            Terminator::AwaitAny { futures, .. } => {
                self.enqueue_cancelled_class();
                self.visit_operand(futures);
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
                Constant::Int(_)
                | Constant::Bigint(_)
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
        let mut any_cleanup_hooks = false;
        for hooks in self.class_hooks.values() {
            for fid in [
                hooks.from_json,
                hooks.to_json,
                hooks.eq,
                hooks.to_string,
                hooks.cleanup,
            ]
            .into_iter()
            .flatten()
            {
                class_hook_fids.insert(fid);
            }
            if hooks.cleanup.is_some() {
                any_cleanup_hooks = true;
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

            let (block_count, stmt_count, body_type_slots, param_abis, ret_abi) =
                match &mir_func.kind {
                    MirFunctionKind::Bytecode(body) => {
                        let (param_abis, ret_abi) =
                            compute_initial_call_abi(mir_func, body, is_class_hook);
                        (
                            body.blocks.len(),
                            body.blocks.iter().map(|b| b.statements.len()).sum(),
                            body_max_type_arg_slots(body),
                            param_abis,
                            ret_abi,
                        )
                    }
                    MirFunctionKind::Builtin { .. } => (
                        0,
                        0,
                        0,
                        vec![CallValAbi::Boxed; mir_func.arity],
                        CallValAbi::Boxed,
                    ),
                };
            let sig_type_params = mir_func
                .signature
                .as_ref()
                .map_or(0, |s| s.type_param_names.len());
            let type_arity = sig_type_params.max(body_type_slots);

            func_id_map.insert(key.clone(), id);
            funcs.push(CompiledFuncSpec {
                id,
                key,
                symbol_name,
                display_name,
                is_closure,
                type_arity,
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
        compute_can_throw(
            self.program,
            &top_level_funcs,
            any_cleanup_hooks,
            &mut funcs,
        );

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
            cancelled_class: self
                .concurrency_types
                .cancelled_class
                .filter(|t| self.seen_types.contains(t)),
            invalid_arg_class: self
                .concurrency_types
                .invalid_arg_class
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

        let json_types = JsonTypes {
            parse_error: self
                .json_types
                .parse_error
                .filter(|t| self.seen_types.contains(t)),
            decode_error: self
                .json_types
                .decode_error
                .filter(|t| self.seen_types.contains(t)),
            serialization_error: self
                .json_types
                .serialization_error
                .filter(|t| self.seen_types.contains(t)),
        };

        let io_types = IoTypes {
            io_error: self
                .io_types
                .io_error
                .filter(|t| self.seen_types.contains(t)),
            timeout_error: self
                .io_types
                .timeout_error
                .filter(|t| self.seen_types.contains(t)),
            invalid_arg_error: self
                .io_types
                .invalid_arg_error
                .filter(|t| self.seen_types.contains(t)),
            parse_error: self
                .io_types
                .parse_error
                .filter(|t| self.seen_types.contains(t)),
            fs_file: self
                .io_types
                .fs_file
                .filter(|t| self.seen_types.contains(t)),
            http_response: self
                .io_types
                .http_response
                .filter(|t| self.seen_types.contains(t)),
            net_tcp_stream: self
                .io_types
                .net_tcp_stream
                .filter(|t| self.seen_types.contains(t)),
            net_tcp_listener: self
                .io_types
                .net_tcp_listener
                .filter(|t| self.seen_types.contains(t)),
            sys_process_output: self
                .io_types
                .sys_process_output
                .filter(|t| self.seen_types.contains(t)),
        };

        let types: Vec<TypeDefId> = self.seen_types.into_iter().collect();

        let strings: Vec<String> = self.strings.into_iter().collect();
        let string_map: FxHashMap<String, usize> = strings
            .iter()
            .enumerate()
            .map(|(i, s)| (s.clone(), i))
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

        ReachableSet {
            funcs,
            func_id_map,
            top_level_funcs,
            trampoline_funcs,
            raw_func_values,
            types,
            concurrency_types,
            json_types,
            io_types,
            needs_io_runtime: self.needs_io_runtime,
            host_types: Vec::new(),
            class_hooks: self.class_hooks,
            interface_rules,
            init_funcs,
            strings,
            string_map,
            static_types,
            static_type_map,
        }
    }
}

/// Why exported function `func` cannot be called through a shared library,
/// or `None` when it can. A host cannot pass type arguments yet, so the
/// library refuses a generic function, and any signature that reaches a
/// type the compiled code erases ([`TypeKey::Erased`]: the library could not
/// check a value for it) or a generic class (an instance needs its type
/// arguments, which compiled code reads from the instance).
pub fn shared_library_refusal(program: &LinkedMirProgram, func: FuncId) -> Option<String> {
    let (pkg_idx, lf) = program.func(func);
    let name = format_func_display_name(program, *pkg_idx, &lf.key);
    let sig = lf.body.signature.as_ref()?;
    if !sig.type_param_names.is_empty() {
        return Some(format!(
            "function `{name}` is generic (a host cannot pass type arguments yet)"
        ));
    }
    let mut seen = FxHashSet::default();
    for (i, t) in sig.param_types.iter().enumerate() {
        let key = template_to_type_key(program, t);
        if let Some(why) = erased_in(program, &key, &mut seen) {
            let param = sig.param_names.get(i).map_or("?", |n| n.as_str());
            return Some(format!("function `{name}`, parameter `{param}`: {why}"));
        }
    }
    let key = template_to_type_key(program, &sig.return_type);
    erased_in(program, &key, &mut seen).map(|why| format!("function `{name}`, result: {why}"))
}

/// Where `key` reaches an erased type or a generic class, through type
/// arguments and the fields of the classes it names (as the boundary library
/// decodes them).
fn erased_in(
    program: &LinkedMirProgram,
    key: &TypeKey,
    seen: &mut FxHashSet<TypeDefId>,
) -> Option<String> {
    let all = |items: &[TypeKey], seen: &mut FxHashSet<TypeDefId>| {
        items.iter().find_map(|k| erased_in(program, k, seen))
    };
    match key {
        TypeKey::Erased => Some(
            "a type the compiled code does not know at run time (a type parameter, a \
             recursive type alias, or a resource, prompt or associated type)"
                .to_string(),
        ),
        TypeKey::Class(id, args) => {
            if let Some(why) = all(args, seen) {
                return Some(why);
            }
            if !seen.insert(*id) {
                return None;
            }
            let def = &program.type_def(*id).1;
            let LocalTypeDecl::Class(class) = &def.decl else {
                return None;
            };
            if class.generic_param_count > 0 {
                return Some(format!(
                    "class `{}` is generic (a host cannot give an instance its type arguments \
                     yet)",
                    def.name.as_str()
                ));
            }
            // An opaque class crosses as a handle: its fields never do.
            if class.rust_type.is_some()
                || class
                    .fields
                    .iter()
                    .any(|f| f.name.as_str().starts_with('_'))
            {
                return None;
            }
            class.fields.iter().find_map(|f| {
                let fk = runtime_ty_to_type_key(program, &f.ty);
                erased_in(program, &fk, seen)
                    .map(|why| format!("field `{}.{}`: {why}", def.name.as_str(), f.name.as_str()))
            })
        }
        TypeKey::Interface(_, items) | TypeKey::Tuple(items) | TypeKey::Union(items) => {
            all(items, seen)
        }
        TypeKey::Array(inner) | TypeKey::Optional(inner) => erased_in(program, inner, seen),
        TypeKey::Map(k, v) => erased_in(program, k, seen).or_else(|| erased_in(program, v, seen)),
        _ => None,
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

/// The name an exported function has in a shared library's `describe`: as
/// [`format_func_display_name`], except that a method is named by its
/// class's qualified name (`namespace.Class.method`, with the package for a
/// class outside the root package), the name the class has in `describe`, so
/// two classes of one name in two namespaces give their methods distinct names.
pub(crate) fn export_func_name(
    program: &LinkedMirProgram,
    pkg_idx: baml_mir_linker::PackageIdx,
    key: &FuncKey,
) -> String {
    let FuncKey::Method { class, name } = key else {
        return format_func_display_name(program, pkg_idx, key);
    };
    let (class_pkg, td) = program.type_def(*class);
    let mut parts: Vec<&str> = Vec::new();
    if class_pkg != &program.root_package {
        parts.push(program.package(*class_pkg).display_name.as_str());
    }
    parts.extend(td.namespace.iter().map(baml_base::Name::as_str));
    parts.push(td.name.as_str());
    format!("{}.{name}", parts.join("."))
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

/// Resolves a direct-call `FuncId` (following `Builtin.loop_form` when compiled)
/// to its [`CompiledFuncId`], if it targets a reachable bytecode function.
fn resolve_direct_bytecode_callee(
    program: &LinkedMirProgram,
    top_level_funcs: &FxHashMap<FuncId, CompiledFuncId>,
    fid: FuncId,
) -> Option<CompiledFuncId> {
    let (_, lf) = program.func(fid);
    match &lf.body.kind {
        MirFunctionKind::Bytecode(_) => top_level_funcs.get(&fid).copied(),
        MirFunctionKind::Builtin { .. } => lf
            .body
            .loop_form
            .and_then(|loop_fid| top_level_funcs.get(&loop_fid).copied()),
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
            let Some(callee_cfid) = resolve_direct_bytecode_callee(program, top_level_funcs, *fid)
            else {
                continue;
            };
            let effective_len = args.len().saturating_sub(usize::from(*has_trace));
            let value_arg_ops = &args[(*ntypeargs).min(effective_len)..effective_len];
            let callee_arity = funcs[callee_cfid.as_usize()].arity;
            for i in 0..callee_arity {
                if i >= value_arg_ops.len()
                    || matches!(value_arg_ops[i], Operand::Constant(Constant::OmittedArg))
                {
                    demotions.push((callee_cfid, i));
                }
            }
        }
    }
    for (cfid, p_idx) in demotions {
        funcs[cfid.as_usize()].param_abis[p_idx] = CallValAbi::Boxed;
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

/// Returns `true` if lowering `rvalue` can raise an exception or trigger a GC
/// that may invoke a class `cleanup` hook (when `any_cleanup_hooks` is true).
fn rvalue_can_throw(rvalue: &Rvalue, any_cleanup_hooks: bool) -> bool {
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
            match (kind, op) {
                (
                    OperandKind::Int | OperandKind::Bigint,
                    BinOp::Div | BinOp::Mod | BinOp::Shl | BinOp::Shr,
                ) => true,
                (
                    OperandKind::Bigint,
                    BinOp::Add
                    | BinOp::Sub
                    | BinOp::Mul
                    | BinOp::BitAnd
                    | BinOp::BitOr
                    | BinOp::BitXor,
                ) => any_cleanup_hooks,
                (OperandKind::String, BinOp::Add) => any_cleanup_hooks,
                _ => false,
            }
        }

        Rvalue::ConcatStrings(ops) | Rvalue::Array(_, ops) => {
            any_cleanup_hooks || ops.iter().any(operand_has_index)
        }

        Rvalue::Map(_, _, _) | Rvalue::VirtualFieldAccess { .. } => true,

        Rvalue::Aggregate { kind, fields } => {
            any_cleanup_hooks
                || matches!(
                    kind,
                    AggregateKind::Class {
                        finalizable: true,
                        ..
                    }
                )
                || fields.iter().any(operand_has_index)
        }

        Rvalue::MakeClosure { captures, .. } => {
            any_cleanup_hooks || captures.iter().any(operand_has_index)
        }
        Rvalue::MakeBoundMethod { receiver, .. } => {
            any_cleanup_hooks || operand_has_index(receiver)
        }

        Rvalue::LoadType { .. }
        | Rvalue::MakeGenericFunction { .. }
        | Rvalue::TraceHookSettings { .. } => false,

        Rvalue::Uint8Array(_) => any_cleanup_hooks,

        Rvalue::SatisfiesBound { .. }
        | Rvalue::MakeVirtualBoundMethod { .. }
        | Rvalue::MakeVirtualFunction { .. }
        | Rvalue::CurrentPackage => true,
    }
}

/// Returns `true` if a `lower_builtin_call` key can set `has_exception`.
/// Every builtin arm in `lower.rs` that emits `emit_exception_check` (or any
/// unknown builtin) returns `true`; allocating-only builtins return
/// `any_cleanup_hooks`; pure non-allocating builtins return `false`.
fn builtin_can_throw(native_key: &str, any_cleanup_hooks: bool) -> bool {
    match native_key {
        // Pure non-allocating, non-throwing builtins.
        "baml.Array.length"
        | "baml.Array.at"
        | "baml.Map.length"
        | "baml.Map.has"
        | "baml.Map.get"
        | "baml.json.field"
        | "baml.String.char_count"
        | "baml.String.length"
        | "baml.String.byte_length"
        | "baml.Uint8Array.length"
        | "baml._cleanup_begin"
        | "baml.future.Future.cancel"
        | "baml.future.Future.is_settled"
        | "baml.future.Future.is_cancelled"
        | "baml.future.Future.is_result"
        | "baml.future.Future.is_error"
        | "baml.future.Future.state"
        | "baml.future.Future._id"
        | "baml.spawn.CancelToken.cancel"
        | "baml.spawn.CancelToken.is_cancelled"
        | "baml.sync.Semaphore.capacity"
        | "baml.sync.Semaphore.active_count"
        | "baml.sync.Semaphore.queued_count"
        | "baml.sync._admitted"
        | "baml.sync._release_permit"
        | "baml.sync.Permit.release"
        | "baml.sync._exit" => false,

        // Allocating / GC-triggering builtins that never throw on their own,
        // but may run a class `cleanup` hook if any reachable class has one.
        "baml.Array.slice"
        | "baml.Array.reverse"
        | "baml.Array.concat"
        | "baml.Array._copy"
        | "baml.Array._results"
        | "baml.Map.keys"
        | "baml.Map.values"
        | "baml.String.slice"
        | "baml.String.chars"
        | "baml.sys.collect_garbage"
        | "baml.sys.argv"
        | "baml.env.get"
        | "baml.spawn.CancelToken.new"
        | "baml.spawn.CancelToken.any"
        | "baml.sync.Semaphore._admit"
        | "baml.sync._permit"
        | "baml.sync._held"
        | "baml.sync._enter"
        | "baml.Bigint.abs"
        | "baml.Uint8Array.concat"
        | "baml.Uint8Array.slice"
        | "baml.String.to_utf8" => any_cleanup_hooks,

        // All other builtins (Array.push/pop/join, Map.index/set/delete,
        // ToString, Equals, JSON parse/stringify/decode/from/to, println,
        // eprintln, and any unknown key) can throw.
        _ => true,
    }
}

/// Computes local `can_throw` for `spec` and populates `direct_callees` with
/// all direct bytecode callees invoked by `spec`.
fn analyze_func_local_can_throw(
    program: &LinkedMirProgram,
    top_level_funcs: &FxHashMap<FuncId, CompiledFuncId>,
    spec: &CompiledFuncSpec,
    any_cleanup_hooks: bool,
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

    // Prologue allocates a CellObject for any captured parameter.
    if any_cleanup_hooks
        && body
            .locals
            .iter()
            .skip(1)
            .take(spec.arity)
            .any(|l| l.is_captured)
    {
        throws = true;
    }

    for bb in &body.blocks {
        for stmt in &bb.statements {
            match &stmt.kind {
                StatementKind::Assign { destination, value } => {
                    if place_has_index(destination) || rvalue_can_throw(value, any_cleanup_hooks) {
                        throws = true;
                    }
                }
                StatementKind::FreshCell { .. } => {
                    if any_cleanup_hooks {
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
                StatementKind::Drop(_) | StatementKind::Nop => {}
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
                | Terminator::AwaitAny { .. } => {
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
                            if let Some(callee_cfid) =
                                resolve_direct_bytecode_callee(program, top_level_funcs, *fid)
                            {
                                direct_callees.push(callee_cfid);
                            } else {
                                let (_, lf) = program.func(*fid);
                                match &lf.body.kind {
                                    MirFunctionKind::Builtin { native_key, .. } => {
                                        if builtin_can_throw(
                                            native_key.as_deref().unwrap_or(""),
                                            any_cleanup_hooks,
                                        ) {
                                            throws = true;
                                        }
                                    }
                                    MirFunctionKind::Bytecode(_) => {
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

/// `true` for a builtin whose native implementation can park the calling task
/// (sleep, synchronization waits, futures, and every `bex2_io` operation).
fn builtin_may_park(native_key: &str) -> bool {
    is_bex2_io_builtin(native_key)
        || native_key == "baml.sys._sleep"
        || native_key.starts_with("baml.sync.")
        || native_key.starts_with("baml.future.")
}

/// Whether `spec`'s own body can park its task, collecting its direct callees.
/// Conservative: indirect and virtual calls count as parking.
fn analyze_func_local_may_park(
    program: &LinkedMirProgram,
    top_level_funcs: &FxHashMap<FuncId, CompiledFuncId>,
    spec: &CompiledFuncSpec,
    direct_callees: &mut Vec<CompiledFuncId>,
) -> bool {
    let body = spec.mir_body(program);
    let mut parks = false;
    for bb in &body.blocks {
        let Some(term) = &bb.terminator else { continue };
        match term {
            Terminator::Spawn { .. }
            | Terminator::Await { .. }
            | Terminator::AwaitAny { .. }
            | Terminator::CallValue { .. }
            | Terminator::VirtualCall { .. } => parks = true,
            Terminator::Call { callee, .. } => match callee {
                Operand::Constant(
                    Constant::Function(fid)
                    | Constant::GenericFunction { func: fid, .. }
                    | Constant::GlobalInitializer(fid),
                ) => {
                    if let Some(callee_cfid) =
                        resolve_direct_bytecode_callee(program, top_level_funcs, *fid)
                    {
                        direct_callees.push(callee_cfid);
                    } else {
                        let (_, lf) = program.func(*fid);
                        match &lf.body.kind {
                            MirFunctionKind::Builtin { native_key, .. } => {
                                if builtin_may_park(native_key.as_deref().unwrap_or("")) {
                                    parks = true;
                                }
                            }
                            MirFunctionKind::Bytecode(_) => parks = true,
                        }
                    }
                }
                _ => parks = true,
            },
            _ => {}
        }
    }
    parks
}

/// Conservative fixed point: which reachable functions can park their task
/// (directly or through a callee). Indexed like `funcs`. Used to mark exported
/// functions that cannot run on targets without task switching.
///
/// Class hooks (`cleanup`, `Equals`, `ToString`, `FromJson`, `ToJson`) run
/// from the runtime (a collection, `==`, interpolation, JSON), not from a
/// call the MIR shows, so they have no edge. When any hook can park, every
/// function is marked: nearly any function may allocate or compare. That
/// hook is returned too, so a refusal can name it.
pub(crate) fn compute_may_park(
    program: &LinkedMirProgram,
    top_level_funcs: &FxHashMap<FuncId, CompiledFuncId>,
    funcs: &[CompiledFuncSpec],
    class_hooks: &FxHashMap<TypeDefId, ClassHooks>,
) -> (Vec<bool>, Option<FuncId>) {
    let mut may_park = vec![false; funcs.len()];
    let mut edges: Vec<Vec<CompiledFuncId>> = vec![Vec::new(); funcs.len()];
    for (idx, spec) in funcs.iter().enumerate() {
        may_park[idx] =
            analyze_func_local_may_park(program, top_level_funcs, spec, &mut edges[idx]);
    }
    loop {
        let mut changed = false;
        for (caller, callees) in edges.iter().enumerate() {
            if !may_park[caller] && callees.iter().any(|c| may_park[c.as_usize()]) {
                may_park[caller] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // Deterministic: the first such hook in function-id order.
    let wait_hook = class_hooks
        .values()
        .flat_map(|h| [h.from_json, h.to_json, h.eq, h.to_string, h.cleanup])
        .flatten()
        .filter(|fid| {
            top_level_funcs
                .get(fid)
                .is_some_and(|c| may_park[c.as_usize()])
        })
        .min_by_key(|fid| fid.raw());
    if wait_hook.is_some() {
        may_park.fill(true);
    }
    (may_park, wait_hook)
}

/// Conservative monotone fixed-point pass computing `spec.can_throw` across all
/// reachable compiled functions.
fn compute_can_throw(
    program: &LinkedMirProgram,
    top_level_funcs: &FxHashMap<FuncId, CompiledFuncId>,
    any_cleanup_hooks: bool,
    funcs: &mut [CompiledFuncSpec],
) {
    let mut can_throw = vec![false; funcs.len()];
    let mut direct_edges: Vec<Vec<CompiledFuncId>> = vec![Vec::new(); funcs.len()];

    for (idx, spec) in funcs.iter().enumerate() {
        can_throw[idx] = analyze_func_local_can_throw(
            program,
            top_level_funcs,
            spec,
            any_cleanup_hooks,
            &mut direct_edges[idx],
        );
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

#[cfg(test)]
mod tests {
    //! The three callers convert each member first, so every member they pass
    //! is already a normalised key: a plain type, `Null`, `Optional(plain)`,
    //! `Optional(Union[plain..])` or `Union[plain..]`. The `real_*` tests use
    //! only those shapes. The first five of them fail on the old normaliser,
    //! which kept an `Optional(Union)` member's union as one member; the last
    //! three (`int? | string?`, `int? | int`, flat unions) pass there too and
    //! guard what already worked. The `defensive_*` tests pass shapes the
    //! callers never produce (a union holding null or an optional,
    //! `Optional(Null)`, a one-member union): the function must still return a
    //! canonical key for them.

    use super::{TypeKey, normalize_union_keys};

    fn opt(inner: TypeKey) -> TypeKey {
        TypeKey::Optional(Box::new(inner))
    }

    fn union(members: &[TypeKey]) -> TypeKey {
        TypeKey::Union(members.to_vec())
    }

    #[test]
    fn real_optional_union_member_is_spliced() {
        // `(int | string)? | bool`
        let key = normalize_union_keys(vec![
            opt(union(&[TypeKey::Int, TypeKey::String])),
            TypeKey::Bool,
        ]);
        assert_eq!(
            key,
            opt(union(&[TypeKey::Int, TypeKey::String, TypeKey::Bool]))
        );
    }

    #[test]
    fn real_optional_union_member_after_a_plain_member() {
        // `bool | (int | string)?`
        let key = normalize_union_keys(vec![
            TypeKey::Bool,
            opt(union(&[TypeKey::Int, TypeKey::String])),
        ]);
        assert_eq!(
            key,
            opt(union(&[TypeKey::Bool, TypeKey::Int, TypeKey::String]))
        );
    }

    #[test]
    fn real_optional_union_member_duplicate_is_dropped() {
        // `(int | bool)? | bool`
        let key = normalize_union_keys(vec![
            opt(union(&[TypeKey::Int, TypeKey::Bool])),
            TypeKey::Bool,
        ]);
        assert_eq!(key, opt(union(&[TypeKey::Int, TypeKey::Bool])));
    }

    #[test]
    fn real_union_and_optional_union_members() {
        // `(int | string) | (float | bool)?`
        let key = normalize_union_keys(vec![
            union(&[TypeKey::Int, TypeKey::String]),
            opt(union(&[TypeKey::Float, TypeKey::Bool])),
        ]);
        assert_eq!(
            key,
            opt(union(&[
                TypeKey::Int,
                TypeKey::String,
                TypeKey::Float,
                TypeKey::Bool,
            ]))
        );
    }

    #[test]
    fn real_three_levels_built_like_the_callers() {
        // `((int | (string | float?)?) | bool)?`, each level normalised before
        // it becomes a member of the next, as the recursive callers do.
        let float_opt = normalize_union_keys(vec![TypeKey::Float, TypeKey::Null]);
        let level1 = normalize_union_keys(vec![
            normalize_union_keys(vec![TypeKey::String, float_opt]),
            TypeKey::Null,
        ]);
        let level2 = normalize_union_keys(vec![TypeKey::Int, level1]);
        let level3 = normalize_union_keys(vec![level2, TypeKey::Bool]);
        let key = normalize_union_keys(vec![level3, TypeKey::Null]);
        assert_eq!(
            key,
            opt(union(&[
                TypeKey::Int,
                TypeKey::String,
                TypeKey::Float,
                TypeKey::Bool,
            ]))
        );
    }

    #[test]
    fn real_two_optionals_share_one_null() {
        // `int? | string?`
        let key = normalize_union_keys(vec![opt(TypeKey::Int), opt(TypeKey::String)]);
        assert_eq!(key, opt(union(&[TypeKey::Int, TypeKey::String])));
    }

    #[test]
    fn real_optional_and_its_inner_type() {
        // `int? | int`
        let key = normalize_union_keys(vec![opt(TypeKey::Int), TypeKey::Int]);
        assert_eq!(key, opt(TypeKey::Int));
    }

    #[test]
    fn real_flat_union_is_unchanged() {
        let flat = vec![TypeKey::Int, TypeKey::String, TypeKey::Bool];
        assert_eq!(normalize_union_keys(flat.clone()), TypeKey::Union(flat));
        let with_null = vec![TypeKey::Int, TypeKey::Null, TypeKey::String];
        assert_eq!(
            normalize_union_keys(with_null),
            opt(union(&[TypeKey::Int, TypeKey::String]))
        );
        assert_eq!(normalize_union_keys(vec![]), TypeKey::Never);
        assert_eq!(normalize_union_keys(vec![TypeKey::Null]), TypeKey::Null);
        assert_eq!(normalize_union_keys(vec![TypeKey::Int]), TypeKey::Int);
    }

    #[test]
    fn defensive_union_holding_null_and_optionals() {
        // `((bool | null) | int) | bool`, the inner unions left un-normalised.
        let key = normalize_union_keys(vec![
            union(&[union(&[TypeKey::Bool, TypeKey::Null]), TypeKey::Int]),
            TypeKey::Bool,
        ]);
        assert_eq!(key, opt(union(&[TypeKey::Bool, TypeKey::Int])));
        // `(int | null) | int`
        let key = normalize_union_keys(vec![union(&[TypeKey::Int, TypeKey::Null]), TypeKey::Int]);
        assert_eq!(key, opt(TypeKey::Int));
    }

    #[test]
    fn defensive_three_levels_un_normalised() {
        // `((int | (string | float?)?) | bool | int)?` with every level raw.
        let key = normalize_union_keys(vec![opt(union(&[
            union(&[
                TypeKey::Int,
                opt(union(&[TypeKey::String, opt(TypeKey::Float)])),
            ]),
            TypeKey::Bool,
            TypeKey::Int,
        ]))]);
        assert_eq!(
            key,
            opt(union(&[
                TypeKey::Int,
                TypeKey::String,
                TypeKey::Float,
                TypeKey::Bool,
            ]))
        );
    }

    #[test]
    fn defensive_degenerate_members() {
        assert_eq!(
            normalize_union_keys(vec![TypeKey::Null, opt(TypeKey::Null)]),
            TypeKey::Null
        );
        assert_eq!(
            normalize_union_keys(vec![union(&[TypeKey::Int]), TypeKey::Int]),
            TypeKey::Int
        );
    }
}
