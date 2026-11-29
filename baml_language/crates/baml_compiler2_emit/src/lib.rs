//! Code generation for BAML (compiler2 pipeline).
//!
//! Compiles MIR2 to bytecode for the BAML VM using stackification.

mod analysis;
mod emit;
mod items;
mod package;
mod pull_semantics;
mod refs;
mod stack_carry;
#[cfg(any(debug_assertions, test))]
mod verifier;

use std::collections::{HashMap, HashSet};

pub use analysis::OptLevel;
use baml_base::Span;
// HIR item-data firewall — enumeration + lookup queries in place of the raw
// item tree.
use baml_compiler2_hir::item_data::{function_data, function_llm_meta};
use baml_compiler2_hir::{contributions::Definition, loc::FunctionLoc, package::world_files};
use baml_compiler2_mir::{
    BuiltinKind, MirFunctionBody, MirFunctionKind, Operand, Place, RuntimeTy, Rvalue,
    StatementKind, definition_display_name, lower_function,
    memory::{self, CellId},
};
pub use baml_linker_types::EmittedSubmission;
use bex_vm_types::{
    Bytecode, Function, FunctionKind, FunctionMeta, FunctionOrigin, Object, ObjectPool,
};
pub(crate) use emit::compile_mir_function;
pub use items::owns_no_slot;
pub use package::{emit_package, emit_session_submission};
pub use refs::{function_identity, function_path};

/// The wire origin of an emitted function: every function of a stdlib file
/// is a builtin, whatever its metadata says; otherwise the metadata's.
fn emitted_function_origin(
    is_builtin_file: bool,
    origin: baml_compiler2_ast::FunctionOrigin,
) -> FunctionOrigin {
    if is_builtin_file {
        FunctionOrigin::Builtin
    } else {
        match origin {
            baml_compiler2_ast::FunctionOrigin::UserDefined => FunctionOrigin::UserDefined,
            baml_compiler2_ast::FunctionOrigin::Companion => FunctionOrigin::Companion,
            // A test registrar is language-internal machinery on the wire.
            baml_compiler2_ast::FunctionOrigin::Internal
            | baml_compiler2_ast::FunctionOrigin::TestInitializer => FunctionOrigin::Internal,
            baml_compiler2_ast::FunctionOrigin::AutoDerive => FunctionOrigin::AutoDerive,
        }
    }
}

/// Read-only snapshot of class field metadata: a class's fields (name +
/// type, in field order) by the class's identity.
///
/// Built once from the declarations (`layout::class_fields`) before function
/// bodies are compiled, so codegen resolves field names and types without
/// reading the object pool (a hard requirement for parallel emit, whose
/// workers compile against fragment pools that don't contain the
/// pre-existing objects).
pub(crate) type ClassFieldSnapshot<'db> = HashMap<
    baml_compiler2_hir_ty::extern_loc::ClassRef<'db>,
    Vec<(String, baml_compiler2_mir::RuntimeTy)>,
>;

/// Context for MIR codegen.
pub(crate) struct MirCodegenContext<'db, 'ctx, 'obj, 'w> {
    /// The database link names are rendered through at the codegen boundary.
    pub db: &'ctx dyn baml_compiler2_mir::Db,
    /// The resolution surface every declaration reference goes through
    /// ([`refs::PackageRefs`]); built once per pass, it outlives the body.
    pub refs: &'obj mut refs::PackageRefs<'w, 'db>,
    pub class_fields: &'ctx ClassFieldSnapshot<'db>,
    pub objects: &'obj mut ObjectPool,
    /// Program-absolute index of `objects[0]`: 0 when `objects` is the whole
    /// program pool (serial emit), the Stage-B watermark when it is a
    /// worker-local fragment pool (parallel emit).
    pub objects_base: usize,
    /// Maps MIR lambda index → `ObjectPool` index of the compiled lambda `Function`.
    /// Parallel to `lambda_names`. Empty for non-lambda functions.
    pub lambda_object_indices: &'ctx [usize],
    /// Lambda debug names, parallel to `lambda_object_indices`.
    pub lambda_names: &'ctx [String],
    /// Compile-time types for captures in the function currently being emitted.
    pub capture_types: &'ctx [RuntimeTy],
    /// Capture slots whose cells may be touched by spawned code.
    pub spawn_capture_indices: &'ctx HashSet<usize>,
}

/// Database trait for compiler2 emit queries.
#[salsa::db]
pub trait Db: baml_compiler2_mir::Db {
    /// Mint an owned database handle that shares this database's storage, for
    /// MOVING into a worker thread.
    ///
    /// Parallel MIR lowering (Stage A of `emit_functions_parallel`) clones one
    /// handle per work chunk on the calling thread — the database type is
    /// expected to be `Send` but not `Sync`, so workers can never share `&db`.
    /// All clones share one salsa memo table (the rust-analyzer concurrency
    /// model), so a query computed by one worker is a cache hit for the rest.
    ///
    /// The default returns `None`, which keeps every salsa read on the calling
    /// thread (Stage A stays serial). `ProjectDatabase` overrides this with
    /// `Clone` (an `Arc` bump).
    fn parallel_db_handle(&self) -> Option<Box<dyn Db + Send>> {
        None
    }
}

/// Errors that can occur during bytecode generation.
#[derive(Debug)]
pub enum LoweringError {
    /// An internal invariant was violated during lowering/decomposition/linking
    /// (a compiler bug), carrying a diagnostic message.
    Internal(String),
    /// The incremental (dirty-only) reuse path cannot reuse the cached image for
    /// this project. Raised in two cases: a caller-clean file is missing from
    /// `prev_units` (a corrupt / stale cached image); or a dirty top-level `let`
    /// initializer interns a generic-function value already owned by a clean file
    /// (the design §9 R1 tail edge). Not a compiler fault: callers silently fall
    /// back to a full compile, which is byte-identical.
    ReuseUnsupported(String),
}

impl std::fmt::Display for LoweringError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Internal(msg) => write!(f, "internal lowering error: {msg}"),
            Self::ReuseUnsupported(msg) => {
                write!(f, "per-file bytecode reuse unsupported: {msg}")
            }
        }
    }
}

impl std::error::Error for LoweringError {}

pub use bex_vm_types::Program as ProgramAlias;

/// The conservative source-content identity of `root`'s program file set
/// (profiling streams spec §2.3): any byte change in any project file, or a
/// compiler version change, yields a new hash. Stdlib stubs are excluded —
/// they are a compiler-build constant already covered by the version input.
pub fn project_source_content_hash(db: &dyn crate::Db, root: baml_base::SourceRoot) -> [u8; 32] {
    // The `<builtin>/` path prefix is the wire-contract spelling of "stdlib
    // stub" (and of runtime mount stubs), the same rule `builtin_count`
    // keys on — filtering by root KIND here would diverge for databases
    // that hold both source stdlib and mount-stub roots.
    let files: Vec<(String, String)> = world_files(db, root)
        .iter()
        .filter(|file| !file.path(db).to_string_lossy().starts_with("<builtin>/"))
        .map(|file| {
            (
                file.path(db).to_string_lossy().into_owned(),
                file.text(db).clone(),
            )
        })
        .collect();
    bex_vm_types::identity::program_content_hash(
        files
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_bytes())),
    )
}

/// Stamp signature metadata onto a compiled `Function` — the single writer
/// for both top-level declarations (MIR's `runtime_signature` query) and
/// lambdas (metadata recorded by MIR's `lower_lambda` on
/// `MirFunction::signature`).
fn apply_signature_metadata(
    f: &mut Function,
    sig: &baml_compiler2_mir::RuntimeSignature,
    anchor: &mut refs::PackageRefs<'_, '_>,
) {
    f.param_names.clone_from(&sig.param_names);
    f.param_types = sig
        .param_types
        .iter()
        .map(|ty| anchor.anchor_template(ty))
        .collect();
    f.param_has_default.clone_from(&sig.param_has_default);
    f.return_type = anchor.anchor_template(&sig.return_type);
    f.throws_type = anchor.anchor_template(&sig.throws_type);
    f.docstring.clone_from(&sig.docstring);
    f.display_type_params.clone_from(&sig.display_type_params);
    f.type_param_names.clone_from(&sig.type_param_names);
    f.generic_param_bounds = sig
        .generic_param_bounds
        .iter()
        .map(|bounds| {
            bounds
                .iter()
                .map(|bound| bex_vm_types::types::InterfaceBound {
                    interface: anchor.head(&bound.interface),
                    args: bound
                        .args
                        .iter()
                        .map(|ty| anchor.anchor_template(ty))
                        .collect(),
                    assoc: bound
                        .assoc
                        .iter()
                        .map(|(name, ty)| (name.clone(), anchor.anchor_template(ty)))
                        .collect(),
                })
                .collect()
        })
        .collect();
    f.display_param_types.clone_from(&sig.display_param_types);
    f.display_return_type.clone_from(&sig.display_return_type);
}

/// Root-relative display path for `file` (our `-trimpath`).
///
/// `Function::source_file` is display/metadata-only (backtraces, event
/// metadata, reflection locations) — never opened from disk — so stripping
/// the root keeps the checkout's location out of the unit: a cached or packed
/// blob reads the same wherever the package lives (a dependency checked out
/// under two paths is one package), and backtraces are machine-independent.
/// A `Stdlib` root keeps its path verbatim: it is the virtual
/// `<builtin>/<package>/…`, location-free already, and the `<builtin>/`
/// prefix is the wire contract the traceback filter reads
/// (`bex_vm_types::errors::BUILTIN_SOURCE_PREFIX`).
fn relative_source_path(db: &dyn baml_compiler2_mir::Db, file: baml_base::SourceFile) -> String {
    let root = file.source_root(db);
    match root.kind(db) {
        baml_base::SourceRootKind::Workspace
        | baml_base::SourceRootKind::Dependency
        | baml_base::SourceRootKind::Dynamic => {
            baml_compiler2_hir::file_package::root_relative_path(db, file)
                .display()
                .to_string()
        }
        baml_base::SourceRootKind::Stdlib => file.path(db).display().to_string(),
    }
}

/// Build a table of byte offsets where each line starts in the source text.
///
/// Returns `[0, offset_of_line_2, offset_of_line_3, ...]`.
#[allow(clippy::cast_possible_truncation)]
fn build_line_starts(text: &str) -> Vec<u32> {
    let mut starts = vec![0u32];
    for (i, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push((i + 1) as u32);
        }
    }
    starts
}

#[derive(Clone, Default)]
struct LambdaCaptureInfo {
    capture_types: Vec<RuntimeTy>,
    spawn_capture_indices: HashSet<usize>,
}

fn unknown_capture_ty() -> RuntimeTy {
    RuntimeTy::Unknown
}

fn resolve_capture_operand_type<'db>(
    body: &MirFunctionBody<'db>,
    parent_capture_types: &[RuntimeTy],
    operand: &Operand<'db>,
) -> Option<RuntimeTy> {
    match operand {
        Operand::Constant(c) => match c {
            baml_compiler2_mir::Constant::Int(_) => Some(RuntimeTy::int()),
            baml_compiler2_mir::Constant::Bigint(_) => Some(RuntimeTy::bigint()),
            baml_compiler2_mir::Constant::Float(_) => Some(RuntimeTy::float()),
            baml_compiler2_mir::Constant::String(_) => Some(RuntimeTy::string()),
            baml_compiler2_mir::Constant::Bool(_) => Some(RuntimeTy::bool()),
            baml_compiler2_mir::Constant::Null => Some(RuntimeTy::null()),
            _ => None,
        },
        Operand::Copy(place) | Operand::Move(place) => {
            resolve_capture_place_type(body, parent_capture_types, place)
        }
    }
}

fn resolve_capture_place_type(
    body: &MirFunctionBody<'_>,
    parent_capture_types: &[RuntimeTy],
    place: &Place,
) -> Option<RuntimeTy> {
    match place {
        Place::Local(local) => body.locals.get(local.0).map(|decl| decl.ty.clone()),
        Place::Capture(idx) => parent_capture_types.get(*idx).cloned(),
        Place::Deref(CellId::Local(local)) => body.locals.get(local.0).map(|decl| decl.ty.clone()),
        Place::Deref(CellId::Capture(idx)) => parent_capture_types.get(*idx).cloned(),
        Place::Field { .. } | Place::Index { .. } => None,
    }
}

fn collect_lambda_capture_infos(
    body: &MirFunctionBody<'_>,
    lambda_count: usize,
    parent_capture_types: &[RuntimeTy],
    parent_spawn_capture_indices: &HashSet<usize>,
) -> Vec<LambdaCaptureInfo> {
    let mut infos = vec![LambdaCaptureInfo::default(); lambda_count];
    let shared_cells = memory::spawn_shared_cells(body);

    for block in &body.blocks {
        for statement in &block.statements {
            let StatementKind::Assign { value, .. } = &statement.kind else {
                continue;
            };
            let Rvalue::MakeClosure {
                lambda_idx,
                captures,
                ..
            } = value
            else {
                continue;
            };
            let Some(info) = infos.get_mut(*lambda_idx) else {
                continue;
            };

            info.capture_types = captures
                .iter()
                .map(|capture| {
                    resolve_capture_operand_type(body, parent_capture_types, capture)
                        .unwrap_or_else(unknown_capture_ty)
                })
                .collect();

            // A capture is shared with a task when this body spawns something
            // reaching its cell, or when it forwards one of this body's own
            // captures that an enclosing body already shares.
            for (capture_idx, capture) in captures.iter().enumerate() {
                let (Operand::Copy(place) | Operand::Move(place)) = capture else {
                    continue;
                };
                let cell = CellId::try_from(place.clone())
                    .unwrap_or_else(|_| unreachable!("a capture operand is a cell pointer"));
                let shared = shared_cells.contains(&cell)
                    || matches!(cell, CellId::Capture(idx) if parent_spawn_capture_indices.contains(&idx));
                if shared {
                    info.spawn_capture_indices.insert(capture_idx);
                }
            }
        }
    }

    infos
}

/// Identity of one Pass-4 function before MIR lowering: the [`FnWorkItem`]
/// fields known from enumeration alone (Stage A's input).
struct FnSeed {
    file: baml_base::SourceFile,
    local_id: baml_compiler2_hir::ids::LocalItemId<baml_compiler2_hir::ids::FunctionMarker>,
    /// Project-relative source path (`relative_source_path`).
    source_file: String,
    /// Line index of the item's file, shared by every function in the file.
    line_starts: std::sync::Arc<[u32]>,
    is_builtin_file: bool,
}

/// Lower one seed's function to MIR on the given database handle.
///
/// `FunctionLoc` is minted on the SAME handle the lowering reads from — it is
/// a `'db`-interned key, and interning is shared storage, so every handle
/// mints the identical id (and hence the identical memo key).
fn lower_seed<'db>(
    db: &'db dyn baml_compiler2_mir::Db,
    seed: &FnSeed,
    opt: OptLevel,
) -> Result<&'db baml_compiler2_mir::MirFunction<'db>, LoweringError> {
    let function = FunctionLoc::new(db, seed.file, seed.local_id);
    lowered(db, function, lower_function(db, function, opt))
}

/// A function's MIR, or the compile failure its lowering reported: an
/// internal inconsistency leaves a function with no MIR to emit.
fn lowered<'db>(
    db: &'db dyn baml_compiler2_mir::Db,
    function: FunctionLoc<'db>,
    mir: &'db Result<baml_compiler2_mir::MirFunction<'db>, baml_compiler2_mir::MirInternalError>,
) -> Result<&'db baml_compiler2_mir::MirFunction<'db>, LoweringError> {
    mir.as_ref().map_err(|error| {
        internal_lowering_error(
            db,
            function.file(db),
            &definition_display_name(db, Definition::Function(function)),
            error,
        )
    })
}

/// The compile failure for an item of `file` whose lowering reported an
/// internal inconsistency, located by line where the inconsistency was found.
fn internal_lowering_error(
    db: &dyn baml_compiler2_mir::Db,
    file: baml_base::SourceFile,
    item: &str,
    error: &baml_compiler2_mir::MirInternalError,
) -> LoweringError {
    let path = relative_source_path(db, file);
    let at = error.span.map_or_else(
        || path.clone(),
        |span| {
            let line_starts = build_line_starts(file.text(db));
            let line = line_starts.partition_point(|&start| start <= u32::from(span.range.start()));
            format!("{path}:{line}")
        },
    );
    LoweringError::Internal(format!("lowering `{item}` ({at}): {error}"))
}

/// Stage A driver: lower every seed's function to MIR, returned in seed order.
///
/// [`lower_function`] is a tracked salsa query and all database handles share
/// one memo table — so the parallel path WARMS the memo across rayon workers
/// and then re-reads every seed on THIS thread, where each re-read is a cache
/// hit returning a reference branded with the caller's own `'db`.
///
/// The database type is `Send` but deliberately not `Sync` (each salsa handle
/// carries thread-confined query-stack state), so — exactly like
/// `baml_project`'s parallel check — one handle per chunk is cloned on THIS
/// thread and MOVED into its task; all clones share one memo table, so a
/// body lowered (or a scope inferred) by one worker is a cache hit for every
/// other. The first seed is lowered serially before fanning out to warm the
/// file/package-level memos every body read reaches. Tiny batches,
/// single-threaded pools, and databases without handles take the serial loop
/// directly.
fn lower_seed_mirs<'db>(
    db: &'db dyn crate::Db,
    seeds: &[FnSeed],
    opt: OptLevel,
) -> Result<Vec<&'db baml_compiler2_mir::MirFunction<'db>>, LoweringError> {
    // Small chunks keep rayon's work-stealing effective — bodies vary a lot
    // in inference cost — while amortizing the per-task handle clone.
    const CHUNK: usize = 4;
    // Fan-out pays for itself only past a handful of bodies (mirrors the
    // parallel-check threshold in `baml_project`).
    const MIN_PARALLEL: usize = 9;

    let read_all = || seeds.iter().map(|seed| lower_seed(db, seed, opt)).collect();

    if seeds.len() < MIN_PARALLEL || rayon::current_num_threads() <= 1 {
        return read_all();
    }
    let (first, rest) = seeds.split_first().expect("seeds checked non-empty above");

    // Handles are cloned OUTSIDE the rayon scope — a `!Sync` database cannot
    // be borrowed by the (Send) scope closure — and each chunk's handle is
    // MOVED into its task. A database that mints no handles keeps Stage A
    // serial.
    let chunks: Vec<&[FnSeed]> = rest.chunks(CHUNK).collect();
    let mut handles: Vec<Box<dyn crate::Db + Send>> = Vec::with_capacity(chunks.len());
    for _ in &chunks {
        match db.parallel_db_handle() {
            Some(handle) => handles.push(handle),
            None => return read_all(),
        }
    }

    // Warm the shared file/package-level memos before fanning out, so cold
    // workers don't all block on the same shared memo slots.
    lower_seed(db, first, opt)?;

    rayon::scope(move |s| {
        for (chunk, handle) in chunks.into_iter().zip(handles) {
            s.spawn(move |_| {
                let db: &dyn baml_compiler2_mir::Db = &*handle;
                for seed in chunk {
                    // Warming only: the re-read below reports a failure, at
                    // this thread's own `'db`.
                    let _ = lower_seed(db, seed, opt);
                }
            });
        }
    });

    // Every memo is warm: these are cache hits handed back at our own `'db`.
    read_all()
}

/// Interning table for pooled `Object::GenericFunction`s, bucketed by target
/// global slot. Mirrors the serial `emit_constant` scan's equality exactly:
/// same `function` slot and `==` on the `type_args` slice, first pooled match
/// wins.
#[derive(Default)]
struct GenericFunctionInterner {
    by_function: HashMap<usize, Vec<InternedGenericFunction>>,
}

/// One interned instantiation: its type arguments and its final pool index.
type InternedGenericFunction = (Box<[bex_vm_types::RealizedTy]>, usize);

impl GenericFunctionInterner {
    fn get(&self, gf: &bex_vm_types::GenericFunction) -> Option<usize> {
        self.by_function
            .get(&gf.function.raw())?
            .iter()
            .find(|(args, _)| args.as_ref() == gf.type_args.as_ref())
            .map(|(_, idx)| *idx)
    }

    fn insert_if_absent(&mut self, gf: &bex_vm_types::GenericFunction, idx: usize) {
        let bucket = self.by_function.entry(gf.function.raw()).or_default();
        if !bucket
            .iter()
            .any(|(args, _)| args.as_ref() == gf.type_args.as_ref())
        {
            bucket.push((gf.type_args.clone(), idx));
        }
    }
}

/// Build the callable `Function` object for a builtin, or `None` for the
/// kinds that never become callable objects: intrinsics (call sites lower to
/// `StatementKind::Intrinsic`) and BEP-034 `__await_any` (call sites lower to
/// a `Terminator::AwaitAny` suspend point).
fn builtin_emit_function(
    kind: BuiltinKind,
    identity: bex_vm_types::types::FunctionIdentity,
    native_path: &str,
    arity: usize,
) -> Option<Function> {
    let kind = match kind {
        BuiltinKind::Intrinsic | BuiltinKind::AwaitAny | BuiltinKind::Spawn => return None,
        BuiltinKind::Io => {
            let sys_op = bex_vm_types::sys_op_for_path(native_path)
                .unwrap_or_else(|| panic!("unknown sys_op path: {native_path}"));
            FunctionKind::SysOp(sys_op)
        }
        BuiltinKind::Vm => FunctionKind::NativeUnresolved,
    };
    // `$rust_function` bodies dispatch through the codegen-produced native
    // tables, KEYED on `native_path` (`native_key_for`'s codegen-lockstep
    // spelling); `fq_name` is the display name and need not coincide.
    let native_key = matches!(kind, FunctionKind::NativeUnresolved).then(|| native_path.into());
    Some(Function {
        identity,
        source_file: String::new(), // builtins have no source file
        docstring: None,
        arity,
        real_local_count: 0,
        bytecode: Bytecode::default(),
        kind,
        telemetry_function_id: None,
        telemetry_registration: bex_vm_types::FunctionRegistration::default(),
        telemetry_policy_id: bex_vm_types::TelemetryPolicyId::none(),
        hotswap_redirect: bex_vm_types::types::HotswapRedirect::default(),
        local_names: Vec::new(),
        debug_locals: Vec::new(),
        span: Span::fake(),
        return_type: bex_vm_types::TyTemplate::Null,
        param_names: Vec::new(),
        param_types: Vec::new(),
        param_has_default: Vec::new(),
        display_type_params: Vec::new(),
        type_param_names: Vec::new(),
        generic_param_bounds: Vec::new(),
        display_param_types: Vec::new(),
        display_return_type: "null".to_string(),
        throws_type: bex_vm_types::TyTemplate::Never,
        origin: FunctionOrigin::Builtin,
        native_key,
        body_meta: None,
        trace_passthrough: false,
        owner: bex_vm_types::HeapPtr::null(),
    })
}

/// Fill a compiled function's signature, throws, origin, and LLM metadata
/// from the item tree — the Pass-4 tail shared by the serial and parallel
/// passes. Every lookup here is a salsa query, so this always runs on the
/// serial control thread.
#[allow(clippy::too_many_arguments)]
fn attach_function_metadata<'db>(
    db: &'db dyn baml_compiler2_mir::Db,
    func_loc: baml_compiler2_hir::loc::FunctionLoc<'db>,
    is_builtin_file: bool,
    anchor: &mut refs::PackageRefs<'_, '_>,
    compiled_fn: &mut Function,
) {
    let func = function_data(db, func_loc);
    // Set function metadata from signature
    let signature_metadata = baml_compiler2_mir::runtime_signature(db, func_loc);
    apply_signature_metadata(compiled_fn, signature_metadata, anchor);
    compiled_fn.trace_passthrough = func.metadata.trace_passthrough;
    compiled_fn.origin = emitted_function_origin(is_builtin_file, func.metadata.origin);

    // Set LLM-specific body_meta for every LLM function, whether its client is
    // a model string or an expression.
    //
    // NOTE (canary merge): canary removed the runtime `Function.stream_return_type`
    // field and its plumbing (the pre-existing streaming infra from PRs #3362/#3755).
    // The stream return type is now carried by the `@stream` companion's own
    // `return_type` (see `baml_compiler2_ast`'s `companions::llm_stream`), so the
    // old emit-side pre-computation block was dropped. BEP-049 M5e stream-path rendering
    // of `ctx.output_format()` should be re-verified against canary's streaming.
    if function_llm_meta(db, func_loc).is_some() {
        compiled_fn.body_meta = Some(FunctionMeta::Llm);
    } else if baml_compiler2_mir::is_model_invoke(db, func_loc) {
        compiled_fn.body_meta = Some(FunctionMeta::ModelInvoke);
    }
}

/// Compile a flat list of lambda `MirFunction`s into bytecode `Function` objects
/// and register them in `objects`.  Returns a parallel `Vec<(obj_idx, name)>`
/// that can be used to build `lambda_object_indices` and `lambda_names` for the
/// parent function's `MirCodegenContext`.
///
/// "Flat" means we do NOT recurse into nested lambda children here — Phase 3
/// only supports lambdas at one level of nesting inside a top-level function.
/// Nested lambda support (lambdas inside lambdas) comes in a later phase.
#[allow(clippy::too_many_arguments)]
fn compile_lambdas<'db>(
    db: &'db dyn baml_compiler2_mir::Db,
    lambdas: &[baml_compiler2_mir::MirFunction<'db>],
    parent_body: Option<&MirFunctionBody<'db>>,
    parent_capture_types: &[RuntimeTy],
    parent_spawn_capture_indices: &HashSet<usize>,
    line_starts: &[u32],
    source_file: &str,
    refs: &mut refs::PackageRefs<'_, 'db>,
    class_fields: &ClassFieldSnapshot<'db>,
    objects: &mut ObjectPool,
    objects_base: usize,
    opt: OptLevel,
) -> Vec<(usize, String)> {
    let capture_infos = parent_body.map_or_else(
        || vec![LambdaCaptureInfo::default(); lambdas.len()],
        |body| {
            collect_lambda_capture_infos(
                body,
                lambdas.len(),
                parent_capture_types,
                parent_spawn_capture_indices,
            )
        },
    );
    let mut result = Vec::with_capacity(lambdas.len());
    for (lambda_idx, lambda) in lambdas.iter().enumerate() {
        let capture_info = capture_infos.get(lambda_idx).cloned().unwrap_or_default();
        let identity = refs::function_identity(db, &lambda.identity);
        // The operand metadata spells the closure as its identity renders with
        // no package segment — the historical `.<lambda(parent, i)>`.
        let lambda_name = identity.render(None);
        let obj_idx = match &lambda.kind {
            MirFunctionKind::Bytecode(body) => {
                // Recursively compile any nested lambdas within this lambda.
                let nested_info = compile_lambdas(
                    db,
                    &lambda.lambdas,
                    Some(body),
                    &capture_info.capture_types,
                    &capture_info.spawn_capture_indices,
                    line_starts,
                    source_file,
                    &mut *refs,
                    class_fields,
                    objects,
                    objects_base,
                    opt,
                );
                let nested_obj_indices: Vec<usize> =
                    nested_info.iter().map(|(idx, _)| *idx).collect();
                let nested_names: Vec<String> =
                    nested_info.iter().map(|(_, name)| name.clone()).collect();
                let ctx = MirCodegenContext {
                    db,
                    refs: &mut *refs,
                    class_fields,
                    objects,
                    objects_base,
                    lambda_object_indices: &nested_obj_indices,
                    lambda_names: &nested_names,
                    capture_types: &capture_info.capture_types,
                    spawn_capture_indices: &capture_info.spawn_capture_indices,
                };
                let mut f = compile_mir_function(
                    body,
                    lambda.arity,
                    identity,
                    lambda.span,
                    line_starts,
                    ctx,
                    opt,
                );
                f.source_file = source_file.to_string();
                // Stamp the runtime signature `lower_lambda` recorded — the
                // same struct and writer as a top-level declaration (lambdas
                // have no TIR `func_data` to read from). Closure values
                // otherwise carry no signature, which BEP-062's
                // `reflect.signature` / `reflect.call_any` consume.
                if let Some(sig) = &lambda.signature {
                    apply_signature_metadata(&mut f, sig, &mut *refs);
                }
                let idx = objects_base + objects.len();
                objects.push(Object::Function(Box::new(f)));
                idx
            }
            MirFunctionKind::Builtin(_) => {
                // Builtins can't be lambdas — skip.
                continue;
            }
        };
        result.push((obj_idx, lambda_name));
    }
    result
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{HashMap, HashSet},
        path::PathBuf,
        sync::atomic::{AtomicU32, Ordering},
    };

    use baml_base::{FileId, Name, SourceFile, SourceRoot, SourceRootKind, SourceRootTable};
    use baml_compiler2_ast::parse_string_attr_value;
    use baml_compiler2_hir::file_package::file_package;
    use baml_compiler2_mir::RuntimeLowering;
    use salsa::Setter;

    use super::*;

    #[salsa::db]
    pub(crate) struct TestDb {
        storage: salsa::Storage<TestDb>,
        next_file_id: AtomicU32,
        /// Present from construction (`Default` fills them in immediately).
        roots: Option<SourceRootTable>,
        workspace: Option<SourceRoot>,
    }

    impl Default for TestDb {
        fn default() -> Self {
            let mut db = Self {
                storage: salsa::Storage::default(),
                next_file_id: AtomicU32::new(0),
                roots: None,
                workspace: None,
            };
            let workspace = SourceRoot::new(
                &db,
                PathBuf::from("."),
                SourceRootKind::Workspace,
                None,
                Vec::new(),
                None,
                Vec::new(),
            );
            db.roots = Some(SourceRootTable::new(&db, vec![workspace]));
            db.workspace = Some(workspace);
            db
        }
    }

    impl Clone for TestDb {
        fn clone(&self) -> Self {
            Self {
                storage: self.storage.clone(),
                next_file_id: AtomicU32::new(self.next_file_id.load(Ordering::SeqCst)),
                roots: self.roots,
                workspace: self.workspace,
            }
        }
    }

    impl TestDb {
        /// The workspace root every test file lands on.
        pub(crate) fn workspace(&self) -> SourceRoot {
            self.workspace
                .expect("workspace root present from construction")
        }

        /// Add a workspace file (registered on the workspace root).
        pub(crate) fn add_file(&mut self, path: impl Into<PathBuf>, content: &str) -> SourceFile {
            let file_id = FileId::new(self.next_file_id.fetch_add(1, Ordering::SeqCst));
            let root = self
                .workspace
                .expect("workspace root present from construction");
            let file =
                SourceFile::new(self, content.to_string(), path.into(), file_id, false, root);
            let mut files = root.files(self).clone();
            files.push(file);
            root.set_files(self).to(files);
            file
        }
    }

    /// Classes the codegen unit tests build aggregates of.
    pub(crate) const CLASSES_FOR_TESTS: &str =
        "class Box<T> {\n  item T\n}\nclass GuideHooks {\n  a int\n  b int\n}\n";

    /// The declaration of the class named `name` in `file`, for a test that
    /// needs a real [`ClassRef`] behind a MIR aggregate.
    pub(crate) fn class_ref<'db>(
        db: &'db TestDb,
        file: SourceFile,
        name: &str,
    ) -> baml_compiler2_hir_ty::extern_loc::ClassRef<'db> {
        let baml_compiler2_hir::contributions::Definition::Class(class) =
            baml_compiler2_hir::package::package_items(
                db,
                baml_compiler2_hir::file_package::file_package(db, file).root,
            )
            .lookup_type(&[], &Name::new(name))
            .unwrap_or_else(|| panic!("test source declares `{name}`"))
        else {
            panic!("`{name}` is not a class")
        };
        baml_compiler2_hir::loc::DeclRef::Source(class)
    }

    #[salsa::db]
    impl salsa::Database for TestDb {}

    #[salsa::db]
    impl baml_compiler2_hir::Db for TestDb {
        fn source_roots(&self) -> SourceRootTable {
            self.roots.expect("root table present from construction")
        }
    }

    #[salsa::db]
    impl baml_compiler2_mir::Db for TestDb {}

    #[salsa::db]
    impl Db for TestDb {}

    // ── parse_string_attr_value ─────────────────────────────────────────

    #[test]
    fn parse_regular_string() {
        assert_eq!(
            parse_string_attr_value(r#""hello world""#),
            Some("hello world".to_string())
        );
    }

    #[test]
    fn parse_regular_string_with_escapes() {
        assert_eq!(
            parse_string_attr_value(r#""line\nbreak""#),
            Some("line\nbreak".to_string())
        );
        assert_eq!(
            parse_string_attr_value(r#""tab\tstop""#),
            Some("tab\tstop".to_string())
        );
        assert_eq!(
            parse_string_attr_value(r#""a\\b""#),
            Some(r"a\b".to_string())
        );
        assert_eq!(
            parse_string_attr_value(r#""a\"b""#),
            Some(r#"a"b"#.to_string())
        );
    }

    #[test]
    fn parse_single_quoted_string() {
        assert_eq!(
            parse_string_attr_value("'hello world'"),
            Some("hello world".to_string())
        );
    }

    #[test]
    fn parse_empty_regular_string() {
        assert_eq!(parse_string_attr_value(r#""""#), Some(String::new()));
    }

    #[test]
    fn removed_hash_string_returns_none() {
        assert_eq!(parse_string_attr_value("#\"raw text\"#"), None);
        assert_eq!(parse_string_attr_value("##\"raw text\"##"), None);
        assert_eq!(parse_string_attr_value("#\"\"#"), None);
    }

    #[test]
    fn parse_non_string_returns_none() {
        assert_eq!(parse_string_attr_value("vm"), None);
        assert_eq!(parse_string_attr_value("42"), None);
        assert_eq!(parse_string_attr_value("true"), None);
    }

    #[test]
    fn parse_malformed_returns_none() {
        // Unclosed quote: just a bare "
        assert_eq!(parse_string_attr_value("\"unclosed"), None);
    }

    #[test]
    fn function_metadata_reports_defaulted_params() {
        // A real parsed function, not a fabricated item tree: the firewall
        // queries this flows through (`function_in_scope_generic_param_bounds`
        // → `function_data`) are total over Locs minted from a real tree, and
        // panic on ids that were never allocated.
        let mut db = TestDb::default();
        let file = db.add_file(
            "test.baml",
            "function f(required: int, with_default: int = 1, also_required: int) -> int { 1 }",
        );

        let func_loc = baml_compiler2_hir::item_data::file_functions(&db, file)
            .iter()
            .copied()
            .find(|&loc| {
                baml_compiler2_hir::item_data::function_data(&db, loc)
                    .name
                    .as_str()
                    == "f"
            })
            .expect("test file declares `f`");
        let metadata = baml_compiler2_mir::runtime_signature(&db, func_loc);

        assert_eq!(metadata.param_has_default, vec![false, true, false]);
    }

    // ── build_interface_def ─────────────────────────────────────────────

    /// Build the runtime signature for the single interface declared in `source`.
    fn interface_def_for(source: &str, name: &str) -> bex_vm_types::types::InterfaceDef {
        let mut db = TestDb::default();
        let file = db.add_file("test.baml", source);

        let iface_loc = baml_compiler2_hir::item_data::file_interfaces(&db, file)
            .iter()
            .copied()
            .find(|&loc| {
                baml_compiler2_hir::item_data::interface_data(&db, loc)
                    .name
                    .as_str()
                    == name
            })
            .expect("test file declares the interface");
        let aliases = baml_compiler2_mir::ResolvedAliases {
            aliases: HashMap::new(),
            recursive: HashSet::new(),
        };
        let cache = RuntimeLowering {
            aliases: &aliases,
            db: &db,
        };
        let root = file_package(&db, file).root;
        let mut refs = refs::PackageRefs::new(&db, root, refs::Own::Tail);
        items::build_interface_def(
            &db,
            iface_loc,
            &baml_type::DeclName::in_root(root, Vec::new(), baml_base::Name::new(name)),
            refs::unit_tag(0),
            &cache,
            &mut refs,
        )
    }

    /// A declaration is described symbolically — `Self.Item` stays an associated
    /// projection rather than being dropped for want of a receiver to substitute.
    #[test]
    fn interface_def_keeps_self_projections() {
        let def = interface_def_for(
            concat!(
                "interface Src {\n",
                "  type Item\n",
                "  function next(self) -> Self.Item throws never\n",
                "}\n",
            ),
            "Src",
        );
        let next = def
            .methods
            .iter()
            .find(|m| m.name.as_str() == "next")
            .expect("`next` is declared");
        assert!(
            matches!(
                next.returns,
                bex_vm_types::RuntimeTy::AssociatedTypeProjection { .. }
            ),
            "expected a projection return, got {:?}",
            next.returns
        );
    }

    /// Every declared parameter occupies its position: a signature's positional
    /// layout is only meaningful if no parameter can silently vanish from it.
    #[test]
    fn interface_def_keeps_every_parameter_position() {
        let def = interface_def_for(
            concat!(
                "interface Sink<T> {\n",
                "  type Item\n",
                "  function put(self, first: Self.Item, second: T, third: int) -> int throws never\n",
                "}\n",
            ),
            "Sink",
        );
        let put = def
            .methods
            .iter()
            .find(|m| m.name.as_str() == "put")
            .expect("`put` is declared");
        assert_eq!(
            put.args.len(),
            3,
            "the `self` receiver drops, the other three stay: {:?}",
            put.args
        );
        assert!(matches!(put.args[2], bex_vm_types::RuntimeTy::Int));
    }

    /// A `requires` clause is recorded even when it projects through `Self`.
    #[test]
    fn interface_def_keeps_self_projecting_requires() {
        let def = interface_def_for(
            concat!(
                "interface Base {\n",
                "  type Item\n",
                "  function b(self) -> int throws never\n",
                "}\n",
                "interface Derived requires Base<Item = Self.Item> {\n",
                "  type Item\n",
                "  function d(self) -> int throws never\n",
                "}\n",
            ),
            "Derived",
        );
        assert_eq!(
            def.requires.len(),
            1,
            "the `requires` clause must survive lowering: {:?}",
            def.requires
        );
    }
}
