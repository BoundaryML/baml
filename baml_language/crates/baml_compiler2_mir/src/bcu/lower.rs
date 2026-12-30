//! Package-level Salsa queries (`lower_package`, `lower_package_local`) and
//! $O(1)$ `FuncId` index queries.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use baml_base::{LangItem, LangPackage, SourceRoot, lang_item};
use baml_bcu::{
    BcuModule, BcuSpan, COMPILER_VERSION, FuncId, FuncKey, GlobalId, LocalFunc, LocalGlobal,
    LocalTypeDecl, LocalTypeDef, SymbolTable, TypeDefId, WellKnownType, mir as bcu_mir,
};
use baml_compiler2_hir::{
    contributions::Definition,
    item_data::{function_data, let_source_map},
    loc::{FunctionLoc, LetLoc},
    package::{is_served_from_interface, lang_roots, package_functions, visible_packages},
};
use baml_compiler2_hir_ty::package_interface::interface_digest;
use rustc_hash::{FxBuildHasher, FxHashMap};

use super::{
    BcuResolver, ModuleInterner, bcu_function_origin,
    intern::{ImportDelta, InternerCheckpoint, LocalFuncSpec, LocalTypeSpec},
    remap::{remap_local_func_in_place, remap_mir_function_in_place},
};
use crate::{
    MirInternalError, OptLevel, RuntimeLowering, global_runtime_type, is_model_invoke,
    native_key_for,
};

/// Every class of `baml.panics` and `baml.errors`, with the [`WellKnownType`]
/// it is recorded as, or `None` for a class the runtime never reaches by
/// identity.
///
/// A class added to, renamed in, or removed from either namespace must be
/// changed here too; `every_stdlib_panic_and_error_class_is_in_the_table`
/// fails and names the class otherwise.
pub(super) const PANIC_AND_ERROR_CLASSES: &[(LangItem, Option<WellKnownType>)] = &[
    (
        lang_item!(Baml: panics.DivisionByZero),
        Some(WellKnownType::DivisionByZero),
    ),
    (
        lang_item!(Baml: panics.IndexOutOfBounds),
        Some(WellKnownType::IndexOutOfBounds),
    ),
    (
        lang_item!(Baml: panics.InvalidFieldAccess),
        Some(WellKnownType::InvalidFieldAccess),
    ),
    (
        lang_item!(Baml: panics.MapKeyNotFound),
        Some(WellKnownType::MapKeyNotFound),
    ),
    (
        lang_item!(Baml: panics.StackOverflow),
        Some(WellKnownType::StackOverflow),
    ),
    (
        lang_item!(Baml: panics.AssertionFailed),
        Some(WellKnownType::AssertionFailed),
    ),
    (
        lang_item!(Baml: panics.Unreachable),
        Some(WellKnownType::Unreachable),
    ),
    (
        lang_item!(Baml: panics.Cancelled),
        Some(WellKnownType::Cancelled),
    ),
    (
        lang_item!(Baml: panics.UserPanic),
        Some(WellKnownType::UserPanic),
    ),
    (lang_item!(Baml: panics.Exit), Some(WellKnownType::Exit)),
    (
        lang_item!(Baml: panics.AllocFailure),
        Some(WellKnownType::AllocFailure),
    ),
    (
        lang_item!(Baml: panics.HostUnavailable),
        Some(WellKnownType::HostUnavailable),
    ),
    (
        lang_item!(Baml: panics.NegativeBitShift),
        Some(WellKnownType::NegativeBitShift),
    ),
    (lang_item!(Baml: panics.Todo), Some(WellKnownType::Todo)),
    (
        lang_item!(Baml: panics.SdkPanic),
        Some(WellKnownType::SdkPanic),
    ),
    (
        lang_item!(Baml: panics.HostContractViolation),
        Some(WellKnownType::HostContractViolation),
    ),
    (
        lang_item!(Baml: errors.InvalidArgument),
        Some(WellKnownType::InvalidArgument),
    ),
    (
        lang_item!(Baml: errors.Context),
        Some(WellKnownType::ErrorContext),
    ),
    (
        lang_item!(Baml: errors.StackTrace),
        Some(WellKnownType::StackTrace),
    ),
    (
        lang_item!(Baml: errors.StackFrame),
        Some(WellKnownType::StackFrame),
    ),
    (lang_item!(Baml: errors.ParseError), None),
    (lang_item!(Baml: errors.Io), None),
    (lang_item!(Baml: errors.Timeout), None),
    (lang_item!(Baml: errors.Unsupported), None),
    (lang_item!(Baml: errors.AccessError), None),
    (lang_item!(Baml: errors.RenderPrompt), None),
    (lang_item!(Baml: errors.LlmClient), None),
    (lang_item!(Baml: errors.HostCallable), None),
    (lang_item!(Baml: errors.GenericSdkError), None),
    (lang_item!(Baml: errors.CompilationError), None),
    (lang_item!(Baml: errors.TypeMismatch), None),
    (lang_item!(Baml: errors.UnknownError), None),
];

/// Resolves and field-validates every well-known `baml.*` type when lowering
/// [`LangPackage::Baml`], recording exact local [`TypeDefId`]s in the `.bcu`.
fn collect_baml_well_known_types(
    local_type_defs: &[LocalTypeDef],
) -> Vec<(WellKnownType, TypeDefId)> {
    let resolve_and_validate = |item: LangItem, wk: WellKnownType| -> (WellKnownType, TypeDefId) {
        let (idx, td) = local_type_defs
            .iter()
            .enumerate()
            .find(|(_, td)| td.namespace.as_slice() == item.namespace() && td.name == *item.name())
            .unwrap_or_else(|| {
                panic!("well-known stdlib type `{item}` ({wk:?}) missing from `LangPackage::Baml`")
            });
        match (wk.expected_fields(), &td.decl) {
            (Some(expected), LocalTypeDecl::Class(cls)) => {
                let actual: Vec<&str> = cls.fields.iter().map(|f| f.name.as_str()).collect();
                assert_eq!(
                    actual.as_slice(),
                    expected,
                    "well-known stdlib class `{item}` ({wk:?}) fields drifted from runtime layout"
                );
            }
            (None, LocalTypeDecl::Enum(_)) => {}
            (Some(_), other) => {
                panic!("well-known stdlib type `{item}` ({wk:?}) expected Class, got {other:?}")
            }
            (None, other) => {
                panic!("well-known stdlib type `{item}` ({wk:?}) expected Enum, got {other:?}")
            }
        }
        (
            wk,
            TypeDefId::new(u32::try_from(idx).expect("local type_def index fits u32")),
        )
    };

    let mut out = Vec::with_capacity(24);

    for &(item, wk) in PANIC_AND_ERROR_CLASSES {
        if let Some(wk) = wk {
            out.push(resolve_and_validate(item, wk));
        }
    }

    // Remaining well-known `baml.*` runtime types (JSON errors, DefaultHasher, Ordering).
    for (item, wk) in [
        (
            lang_item!(Baml: json.ParseError),
            WellKnownType::JsonParseError,
        ),
        (
            lang_item!(Baml: json.DecodeError),
            WellKnownType::JsonDecodeError,
        ),
        (
            lang_item!(Baml: json.SerializationError),
            WellKnownType::JsonSerializationError,
        ),
        (
            lang_item!(Baml: hash.DefaultHasher),
            WellKnownType::DefaultHasher,
        ),
        (lang_item!(Baml: sys.OsThread), WellKnownType::OsThread),
        (lang_item!(Baml: ops.Ordering), WellKnownType::OrderingEnum),
    ] {
        out.push(resolve_and_validate(item, wk));
    }

    out.sort_by_key(|&(wk, _)| wk);
    out
}

/// Minimum function count before `build_package_local` and `inline_package`
/// fan out across rayon worker threads.
const PARALLEL_LOWER_THRESHOLD: usize = 16;

/// Lower a complete source-backed package `root` directly into a validated
/// [`BcuModule`] at optimization level `opt` (including cross-package O2
/// inlining when `opt >= OptLevel::Two`).
pub fn lower_package(
    db: &dyn crate::Db,
    root: SourceRoot,
    opt: OptLevel,
) -> &Result<Arc<BcuModule>, MirInternalError> {
    if opt >= OptLevel::Two {
        lower_package_o2_tracked(db, root, opt.as_u8())
    } else {
        lower_package_local_tracked(db, root, opt.as_u8())
    }
}

/// Lower a complete source-backed package `root` without cross-function
/// inlining: every function's MIR comes from its own source alone.
///
/// The O2 inliner reads dependency callees from this query so circular calls
/// between packages can never form a Salsa cycle.
pub fn lower_package_local(
    db: &dyn crate::Db,
    root: SourceRoot,
    opt: OptLevel,
) -> &Result<Arc<BcuModule>, MirInternalError> {
    lower_package_local_tracked(db, root, opt.as_u8())
}

#[salsa::tracked(returns(ref), no_eq)]
fn lower_package_local_tracked(
    db: &dyn crate::Db,
    root: SourceRoot,
    opt_raw: u8,
) -> Result<Arc<BcuModule>, MirInternalError> {
    let opt = OptLevel::from_u8(opt_raw);
    let module = build_package_local(db, root, opt)?;
    if cfg!(debug_assertions) {
        module.validate(false).unwrap_or_else(|e| {
            panic!(
                "lower_package_local({:?}, {:?}) produced invalid BcuModule: {e}",
                baml_compiler2_hir::package::package_label(db, root),
                opt
            )
        });
    }
    Ok(Arc::new(module))
}

#[salsa::tracked(returns(ref), no_eq)]
fn lower_package_o2_tracked(
    db: &dyn crate::Db,
    root: SourceRoot,
    opt_raw: u8,
) -> Result<Arc<BcuModule>, MirInternalError> {
    let opt = OptLevel::from_u8(opt_raw);
    let local_module = lower_package_local(db, root, opt)
        .as_ref()
        .map_err(Clone::clone)?;
    let module = inline_package(db, root, local_module, opt)?;
    if cfg!(debug_assertions) {
        module.validate(false).unwrap_or_else(|e| {
            panic!(
                "lower_package({:?}, {:?}) produced invalid BcuModule: {e}",
                baml_compiler2_hir::package::package_label(db, root),
                opt
            )
        });
    }
    Ok(module)
}

/// Declared functions of `root` that own a local `.bcu` slot after Step-1
/// inline compaction (excludes call-site-sensitive `inline` functions, which
/// have `uses_call_site == true`).
#[salsa::tracked(returns(ref))]
pub(crate) fn bcu_declared_functions(db: &dyn crate::Db, root: SourceRoot) -> Vec<FunctionLoc<'_>> {
    package_functions(db, root)
        .iter()
        .copied()
        .filter(|&func| {
            !baml_compiler2_hir_ty::inline_analysis::function_uses_call_site(
                db,
                baml_compiler2_hir::loc::DeclRef::Source(func),
            )
        })
        .collect()
}

#[salsa::tracked(returns(ref))]
fn package_func_id_map(db: &dyn crate::Db, root: SourceRoot) -> FxHashMap<FunctionLoc<'_>, u32> {
    let funcs = bcu_declared_functions(db, root);
    let mut map = FxHashMap::with_capacity_and_hasher(funcs.len(), FxBuildHasher);
    for (idx, &func) in funcs.iter().enumerate() {
        map.insert(func, u32::try_from(idx).expect("funcs fit u32"));
    }
    map
}

/// Look up the [`FuncId`] assigned to a local declared function `func_loc`
/// inside `lower_package(db, root, _)`, or `None` if it owns no slot (e.g.
/// required interface method or call-site intrinsic).
pub fn func_id_for_function<'db>(
    db: &'db dyn crate::Db,
    root: SourceRoot,
    func_loc: FunctionLoc<'db>,
) -> Option<FuncId> {
    package_func_id_map(db, root)
        .get(&func_loc)
        .copied()
        .map(FuncId::new)
}

/// Build a package's local (pre-inlining) [`BcuModule`] directly in
/// `baml_bcu::mir` IR.
fn build_package_local(
    db: &dyn crate::Db,
    root: SourceRoot,
    opt: OptLevel,
) -> Result<BcuModule, MirInternalError> {
    build_package_local_inner(db, root, opt, None)
}

#[cfg(test)]
pub(super) fn build_package_local_with_mode(
    db: &dyn crate::Db,
    root: SourceRoot,
    opt: OptLevel,
    force_parallel: bool,
) -> Result<BcuModule, MirInternalError> {
    build_package_local_inner(db, root, opt, Some(force_parallel))
}

fn build_package_local_inner(
    db: &dyn crate::Db,
    root: SourceRoot,
    opt: OptLevel,
    force_parallel: Option<bool>,
) -> Result<BcuModule, MirInternalError> {
    let mut interner = ModuleInterner::new(db, root);
    let worker_base = interner.checkpoint();
    let lowering = RuntimeLowering::of(db, root);

    // 1. Populate local nominal type definitions in reserved order.
    let local_type_count = interner.local_type_specs.len();
    let mut local_type_defs = Vec::with_capacity(local_type_count);
    for idx in 0..local_type_count {
        let owner = TypeDefId::new(u32::try_from(idx).expect("type_defs fit u32"));
        let (head, decl) = match &interner.local_type_specs[idx] {
            LocalTypeSpec::Class(class_loc, head) => {
                let class_loc = *class_loc;
                let head = head.clone();
                let class_decl = interner.build_local_class_decl(owner, class_loc, &lowering);
                (head, LocalTypeDecl::Class(class_decl))
            }
            LocalTypeSpec::Enum(enum_loc, head) => {
                let enum_loc = *enum_loc;
                let head = head.clone();
                let enum_decl = interner.build_local_enum_decl(owner, enum_loc);
                (head, LocalTypeDecl::Enum(enum_decl))
            }
            LocalTypeSpec::Interface(iface_loc, head) => {
                let iface_loc = *iface_loc;
                let head = head.clone();
                let iface_decl = interner.build_local_interface_decl(iface_loc, &head, &lowering);
                (head, LocalTypeDecl::Interface(iface_decl))
            }
            LocalTypeSpec::RecursiveAlias(_alias_loc, head) => {
                let head = head.clone();
                let definition = interner.build_local_alias_decl(&head, &lowering)?;
                (head, LocalTypeDecl::RecursiveTypeAlias { definition })
            }
        };
        local_type_defs.push(LocalTypeDef {
            namespace: head.namespace().clone(),
            name: head.name().clone(),
            decl,
        });
    }

    // 2. Populate local globals in reserved order.
    let local_let_count = interner.local_lets.len();
    let mut local_globals = Vec::with_capacity(local_let_count);
    for idx in 0..local_let_count {
        let (binding, head) = interner.local_lets[idx].clone();
        let ty = global_runtime_type(db, binding).ok_or_else(|| MirInternalError {
            message: format!(
                "the checker recorded no type for global `{}`",
                crate::definition_display_name(db, Definition::Let(binding))
            ),
            span: None,
        })?;
        let bcu_ty = interner.intern_runtime_ty(&ty);
        let file_id = interner.intern_file(binding.file(db));
        let range = let_source_map(db, binding).span;
        let span = Some(BcuSpan::new(
            file_id,
            u32::from(range.start()),
            u32::from(range.end()),
        ));
        local_globals.push(LocalGlobal {
            namespace: head.namespace().clone(),
            name: head.name().clone(),
            ty: bcu_ty,
            span,
        });
    }

    // 3. Lower every local function directly into `baml_bcu::mir::MirFunction`
    //    at `OptLevel::Zero` so Step-1 mandatory `inline` expansion runs BEFORE
    //    O1/O2 per-function optimization (and so expanded bodies & folded
    //    default-param branches receive full O1/O2 optimization afterwards).
    let local_func_count = interner.local_func_specs.len();
    let is_stdlib_root = lang_roots(db).package_of(root).is_some();
    let mut local_funcs = if fans_out(db, local_func_count, force_parallel) {
        lower_local_funcs_parallel(
            db,
            root,
            &mut interner,
            worker_base,
            is_stdlib_root,
            OptLevel::Zero,
        )?
    } else {
        lower_local_funcs_serial(db, root, &mut interner, is_stdlib_root, OptLevel::Zero)?
    };

    // 4. Package-local `implements` rules, in the exact canonical order used by
    //    `PackageInterface::impls` (`BcuMeta::rows.impls`) so dynamic scion
    //    `DependencyItemKind::ImplMethod(impl_idx)` indices match 1-for-1.
    let mut impl_rules = Vec::new();
    for block in baml_compiler2_hir_ty::package_interface::sorted_package_impl_locs(db, root) {
        if let Some(rule) = crate::impl_rules::build_impl_rule(db, block, &mut interner) {
            impl_rules.push(rule);
        }
    }

    // 4b. BEP-105 Mandatory Step-1 `inline function` expansion (runs at O0, O1,
    //     and O2 before any heuristic optimizer inlining), followed by
    //     per-function optimization at `opt` and compacting out
    //     call-site-sensitive `inline` functions (`uses_call_site == true`).
    super::expand_inline::expand_package_inline_calls(
        db,
        root,
        &mut interner,
        &mut local_funcs,
        &mut local_type_defs,
        &mut impl_rules,
        opt,
        force_parallel,
    );

    let meta_digest = interface_digest(db, root);
    let dependencies =
        baml_compiler2_hir_ty::package_interface::dependencies_of(db, &interner.deps);
    let well_known_types = if lang_roots(db).package_of(root) == Some(LangPackage::Baml)
        && !is_served_from_interface(db, root)
    {
        collect_baml_well_known_types(&local_type_defs)
    } else {
        Vec::new()
    };

    baml_bcu::BcuModuleTables {
        meta_digest,
        compiler_version: COMPILER_VERSION.to_owned(),
        claimed_version: root.claim(db).version,
        dependencies,
        files: interner.files,
        file_line_starts: interner.file_line_starts,
        foreign_file_owners: interner.foreign_file_owners,
        type_defs: SymbolTable::from_parts(local_type_defs, interner.type_imports),
        globals: SymbolTable::from_parts(local_globals, interner.global_imports),
        funcs: SymbolTable::from_parts(local_funcs, interner.func_imports),
        impl_rules,
        global_init_order: interner.global_init_order,
        init_func: interner.init_func,
        test_init: None,
        well_known_types,
    }
    .finish()
    .map_err(|fault| not_deterministic(db, root, fault))
}

/// The tables of `root` have no deterministic form: the compiler built a
/// dependency table that no stored module may hold.
fn not_deterministic(
    db: &dyn crate::Db,
    root: SourceRoot,
    fault: baml_bcu::NotDeterministic,
) -> MirInternalError {
    MirInternalError {
        message: format!(
            "cannot store the unit of package `{}`: {fault}",
            baml_compiler2_hir::package::package_label(db, root)
        ),
        span: None,
    }
}

/// Whether `count` functions are worked on across rayon workers: as
/// `force_parallel` says (tests), else when there are enough of them, more
/// than one thread, and the database hands out worker handles.
fn fans_out(db: &dyn crate::Db, count: usize, force_parallel: Option<bool>) -> bool {
    match force_parallel {
        Some(flag) => flag && count > 0 && db.parallel_mir_db_handle().is_some(),
        None => {
            count >= PARALLEL_LOWER_THRESHOLD
                && rayon::current_num_threads() > 1
                && rayon::current_thread_index().is_none()
                && db.parallel_mir_db_handle().is_some()
        }
    }
}

/// One database handle per worker for `count` functions of a fan-out.
fn worker_handles(db: &dyn crate::Db, count: usize) -> Vec<Box<dyn crate::Db + Send>> {
    let num_workers = rayon::current_num_threads().min(count).max(1);
    (0..num_workers)
        .map(|_| {
            db.parallel_mir_db_handle().unwrap_or_else(|| {
                unreachable!("a fan-out runs only where the database hands out handles")
            })
        })
        .collect()
}

fn lower_one_local_func<'db>(
    db: &'db dyn crate::Db,
    root: SourceRoot,
    interner: &mut ModuleInterner<'db>,
    idx: usize,
    is_stdlib_root: bool,
    opt: OptLevel,
) -> Result<LocalFunc, MirInternalError> {
    enum Step<'db> {
        Declared(FunctionLoc<'db>),
        GlobalInit(LetLoc<'db>, GlobalId),
        PackageInit,
        TagThunk {
            owner: TypeDefId,
            owner_decl: super::intern::TagOwnerDecl<'db>,
            member: Option<u32>,
            index: u32,
        },
        FunctionTagThunk {
            function: FunctionLoc<'db>,
            index: u32,
        },
    }
    let step = match interner.local_func_specs[idx] {
        LocalFuncSpec::Declared(loc) => Step::Declared(loc),
        LocalFuncSpec::GlobalInit { binding, global_id } => Step::GlobalInit(binding, global_id),
        LocalFuncSpec::PackageInit => Step::PackageInit,
        LocalFuncSpec::TagThunk {
            owner,
            owner_decl,
            member,
            index,
        } => Step::TagThunk {
            owner,
            owner_decl,
            member,
            index,
        },
        LocalFuncSpec::FunctionTagThunk { function, index } => {
            Step::FunctionTagThunk { function, index }
        }
    };
    let func_id = FuncId::new(u32::try_from(idx).expect("funcs fit u32"));

    match step {
        Step::Declared(func_loc) => {
            let mut mir =
                crate::lower::lower_function_direct(db, interner, func_id, func_loc, opt)?;
            let key = interner.source_func_key(func_loc);
            let src_file = func_loc.file(db);
            let bcu_file = interner.intern_file(src_file);
            let func_data = function_data(db, func_loc);
            mir.signature = Some(crate::signature::build_runtime_signature(
                db, func_loc, interner,
            ));
            mir.origin = bcu_function_origin(
                is_stdlib_root,
                func_data.metadata.is_language_internal,
                func_data.metadata.origin,
            );
            mir.body_meta = if is_model_invoke(db, func_loc) {
                Some(bcu_mir::FunctionMeta::ModelInvoke)
            } else {
                None
            };
            mir.trace_passthrough = func_data.metadata.trace_passthrough;
            mir.has_trace_hook =
                baml_compiler2_hir::item_data::function_trace_hook(db, func_loc).is_some();
            if let bcu_mir::MirFunctionKind::Builtin {
                kind,
                native_key__vm_only: native_key,
                rust,
            } = &mut mir.kind
            {
                *native_key = is_stdlib_root.then(|| native_key_for(db, func_loc));
                *rust = match kind {
                    bcu_mir::BuiltinKind::Vm | bcu_mir::BuiltinKind::Io => {
                        let crate_name = func_data.rust_crate.clone().or_else(|| {
                            if let FuncKey::Method { class, .. } = &key
                                && let Some(LocalTypeSpec::Class(class_loc, _)) =
                                    interner.local_type_specs.get(class.as_usize())
                            {
                                baml_compiler2_hir::item_data::class_data(db, *class_loc)
                                    .rust_crate
                                    .clone()
                            } else {
                                None
                            }
                        });
                        Some(bcu_mir::RustFnMeta {
                            crate_name,
                            directives: func_data.directives,
                        })
                    }
                    bcu_mir::BuiltinKind::Intrinsic | bcu_mir::BuiltinKind::Spawn => None,
                };
            }
            Ok(LocalFunc {
                key,
                file: Some(bcu_file),
                body: mir,
                tags: interner.build_function_tags(func_loc),
            })
        }
        Step::GlobalInit(binding, global_id) => {
            let mir =
                crate::lower::lower_global_initializer_direct(db, interner, func_id, binding, opt)?;
            let bcu_file = interner.intern_file(binding.file(db));
            Ok(LocalFunc {
                key: FuncKey::GlobalInit(global_id),
                file: Some(bcu_file),
                body: mir,
                tags: Vec::new(),
            })
        }
        Step::PackageInit => {
            let mir = crate::lower::lower_package_init_direct(db, interner, func_id, root)?;
            Ok(LocalFunc {
                key: FuncKey::PackageInit,
                file: None,
                body: mir,
                tags: Vec::new(),
            })
        }
        Step::TagThunk {
            owner,
            owner_decl,
            member,
            index,
        } => {
            let resolved = match owner_decl {
                super::intern::TagOwnerDecl::Class(class_loc) => {
                    let checked = baml_compiler2_hir_ty::tags::checked_class_tags(db, class_loc);
                    match member {
                        None => &checked.class_tags[index as usize],
                        Some(m) => &checked.field_tags[m as usize][index as usize],
                    }
                }
                super::intern::TagOwnerDecl::Enum(enum_loc) => {
                    let checked = baml_compiler2_hir_ty::tags::checked_enum_tags(db, enum_loc);
                    match member {
                        None => &checked.enum_tags[index as usize],
                        Some(m) => &checked.variant_tags[m as usize][index as usize],
                    }
                }
            };
            let mir = crate::lower::lower_tag_thunk_direct(db, interner, func_id, resolved, opt)?;
            let src_file = match owner_decl {
                super::intern::TagOwnerDecl::Class(c) => c.file(db),
                super::intern::TagOwnerDecl::Enum(e) => e.file(db),
            };
            let bcu_file = interner.intern_file(src_file);
            Ok(LocalFunc {
                key: FuncKey::TagThunk {
                    owner,
                    member,
                    index,
                },
                file: Some(bcu_file),
                body: mir,
                tags: Vec::new(),
            })
        }
        Step::FunctionTagThunk { function, index } => {
            let checked = baml_compiler2_hir_ty::tags::checked_function_tags(db, function);
            let resolved = &checked.tags[index as usize];
            let mir = crate::lower::lower_tag_thunk_direct(db, interner, func_id, resolved, opt)?;
            let bcu_file = interner.intern_file(function.file(db));
            Ok(LocalFunc {
                key: FuncKey::FunctionTagThunk {
                    function: Box::new(interner.source_func_key(function)),
                    index,
                },
                file: Some(bcu_file),
                body: mir,
                tags: Vec::new(),
            })
        }
    }
}

fn lower_local_funcs_serial<'db>(
    db: &'db dyn crate::Db,
    root: SourceRoot,
    interner: &mut ModuleInterner<'db>,
    is_stdlib_root: bool,
    opt: OptLevel,
) -> Result<Vec<LocalFunc>, MirInternalError> {
    let local_func_count = interner.local_func_specs.len();
    let mut local_funcs = Vec::with_capacity(local_func_count);
    for idx in 0..local_func_count {
        let local_func = lower_one_local_func(db, root, interner, idx, is_stdlib_root, opt)?;
        local_funcs.push(local_func);
    }
    Ok(local_funcs)
}

fn lower_local_funcs_parallel<'db>(
    db: &'db dyn crate::Db,
    root: SourceRoot,
    interner: &mut ModuleInterner<'db>,
    worker_base: InternerCheckpoint,
    is_stdlib_root: bool,
    opt: OptLevel,
) -> Result<Vec<LocalFunc>, MirInternalError> {
    type WorkerItem = Result<(LocalFunc, ImportDelta), MirInternalError>;

    // Record tracked Salsa dependencies on the calling thread's `db` before
    // fanning out to cloned worker handles (whose query stacks do not record
    // dependencies into `lower_package_local_tracked`).
    for &file in root.files(db) {
        let _ = file.text(db);
    }
    for &pkg_root in visible_packages(db, root) {
        // `build_runtime_signature` -> `Viewpoint::display_package` reads
        // `self_name`, which `interface_digest` does not read on non-stdlib /
        // interface-served roots.
        let _ = pkg_root.self_name(db);
        // Skip `root` itself here: `build_package_local_inner` already calls
        // `interface_digest(db, root)` after workers complete, avoiding serial
        // pre-computation ahead of the parallel fan-out.
        if pkg_root != root {
            let _ = interface_digest(db, pkg_root);
        }
    }
    if let Some(seeded) = db.seeded_throw_facts() {
        let _ = seeded.by_file(db);
    }
    if let Some(seeded) = db.seeded_callable_throws() {
        let _ = seeded.by_file(db);
    }
    if let Some(seeded) = db.seeded_stdlib_interface() {
        let _ = seeded.by_package(db);
    }

    let local_func_count = interner.local_func_specs.len();
    let handles = worker_handles(db, local_func_count);
    let num_workers = handles.len();

    let mut worker_outputs: Vec<Vec<(usize, WorkerItem)>> =
        (0..num_workers).map(|_| Vec::new()).collect();
    let next_idx = AtomicUsize::new(0);
    let first_error_idx = AtomicUsize::new(usize::MAX);

    rayon::scope(|s| {
        for (handle, out) in handles.into_iter().zip(worker_outputs.iter_mut()) {
            let next_idx = &next_idx;
            let first_error_idx = &first_error_idx;
            s.spawn(move |_| {
                let first_idx = next_idx.fetch_add(1, Ordering::Relaxed);
                if first_idx >= local_func_count
                    || first_idx >= first_error_idx.load(Ordering::Relaxed)
                {
                    return;
                }
                let worker_db: &dyn crate::Db = &*handle;
                // The calling thread may steal a task from `rayon::scope`
                // while still inside `lower_package_local_tracked` (with the
                // outer `db` attached in Salsa's TLS). `attach_allow_change`
                // scopes `worker_db` cleanly and restores the outer attachment
                // on exit.
                salsa::attach_allow_change(worker_db, || {
                    let mut worker_interner = ModuleInterner::new(worker_db, root);
                    let cp = worker_interner.checkpoint();
                    debug_assert_eq!(cp, worker_base);
                    let mut idx = first_idx;
                    loop {
                        match lower_one_local_func(
                            worker_db,
                            root,
                            &mut worker_interner,
                            idx,
                            is_stdlib_root,
                            opt,
                        ) {
                            Ok(local_func) => {
                                let delta = worker_interner.drain_delta(cp);
                                out.push((idx, Ok((local_func, delta))));
                            }
                            Err(err) => {
                                let _ = worker_interner.drain_delta(cp);
                                first_error_idx.fetch_min(idx, Ordering::Relaxed);
                                out.push((idx, Err(err)));
                                break;
                            }
                        }
                        idx = next_idx.fetch_add(1, Ordering::Relaxed);
                        if idx >= local_func_count || idx >= first_error_idx.load(Ordering::Relaxed)
                        {
                            break;
                        }
                    }
                });
            });
        }
    });

    let mut earliest_err: Option<(usize, MirInternalError)> = None;
    let mut slots: Vec<Option<(LocalFunc, ImportDelta)>> =
        (0..local_func_count).map(|_| None).collect();
    for batch in worker_outputs {
        for (idx, res) in batch {
            match res {
                Ok(item) => slots[idx] = Some(item),
                Err(err) => {
                    if earliest_err.as_ref().is_none_or(|(best, _)| idx < *best) {
                        earliest_err = Some((idx, err));
                    }
                }
            }
        }
    }
    if let Some((_, err)) = earliest_err {
        return Err(err);
    }

    let mut local_funcs = Vec::with_capacity(local_func_count);
    for slot in slots {
        let (mut local_func, delta) = slot.expect("every local function index was lowered");
        let remap = interner.merge_delta(worker_base, delta);
        if !remap.is_identity() {
            remap_local_func_in_place(&mut local_func, &remap);
        }
        local_funcs.push(local_func);
    }
    Ok(local_funcs)
}

/// Run O2 inlining and post-inlining cleanup over every declared function in
/// `local_module`, appending any newly-referenced foreign symbols as imports.
fn inline_package(
    db: &dyn crate::Db,
    root: SourceRoot,
    local_module: &Arc<BcuModule>,
    opt: OptLevel,
) -> Result<Arc<BcuModule>, MirInternalError> {
    inline_package_inner(db, root, local_module, opt, None)
}

#[cfg(test)]
pub(super) fn inline_package_with_mode(
    db: &dyn crate::Db,
    root: SourceRoot,
    local_module: &Arc<BcuModule>,
    opt: OptLevel,
    force_parallel: bool,
) -> Result<Arc<BcuModule>, MirInternalError> {
    inline_package_inner(db, root, local_module, opt, Some(force_parallel))
}

fn inline_package_inner(
    db: &dyn crate::Db,
    root: SourceRoot,
    local_module: &Arc<BcuModule>,
    opt: OptLevel,
    force_parallel: Option<bool>,
) -> Result<Arc<BcuModule>, MirInternalError> {
    let declared_count = bcu_declared_functions(db, root).len();
    if fans_out(db, declared_count, force_parallel) {
        inline_package_parallel(db, root, local_module, declared_count, opt)
    } else {
        inline_package_serial(db, root, local_module, opt)
    }
}

fn inline_one_func<'db>(
    interner: &mut ModuleInterner<'db>,
    local_module: &BcuModule,
    foreign_resolvers: &mut FxHashMap<SourceRoot, (&'db BcuModule, BcuResolver<'db, 'db>)>,
    idx: usize,
    func_loc: FunctionLoc<'db>,
    func: &mut bcu_mir::MirFunction,
    opt: OptLevel,
) -> bool {
    let func_id = FuncId::new(u32::try_from(idx).expect("funcs fit u32"));
    let callee = bcu_mir::InlineCallee::Func(func_id);
    if crate::optimize::inline::inline_function(
        interner,
        local_module,
        foreign_resolvers,
        func_loc,
        &callee,
        func,
        opt,
    ) {
        crate::optimize::optimize_function_tree(interner, &callee, func, opt);
        if crate::optimize::inline::release_cells(func) {
            crate::optimize::optimize_function_tree(interner, &callee, func, opt);
        }
        true
    } else {
        false
    }
}

/// Binds `local_module`'s dependencies so the inliner can add to them. Fails
/// when two packages `root` reaches have the same interface, and the module
/// names one of them by that interface's digest.
fn resolve_for_inlining<'db>(
    db: &'db dyn crate::Db,
    root: SourceRoot,
    local_module: &BcuModule,
) -> Result<ModuleInterner<'db>, MirInternalError> {
    ModuleInterner::from_module(db, root, local_module).map_err(|error| MirInternalError {
        message: format!("cannot resolve the package's dependencies: {error}"),
        span: None,
    })
}

fn inline_package_serial<'db>(
    db: &'db dyn crate::Db,
    root: SourceRoot,
    local_module: &Arc<BcuModule>,
    opt: OptLevel,
) -> Result<Arc<BcuModule>, MirInternalError> {
    let mut interner = resolve_for_inlining(db, root, local_module)?;
    let mut foreign_resolvers: FxHashMap<SourceRoot, (&'db BcuModule, BcuResolver<'db, 'db>)> =
        FxHashMap::default();
    let mut local_funcs = local_module.funcs.locals().to_vec();
    let mut any_changed = false;

    for (idx, &func_loc) in bcu_declared_functions(db, root).iter().enumerate() {
        if inline_one_func(
            &mut interner,
            local_module,
            &mut foreign_resolvers,
            idx,
            func_loc,
            &mut local_funcs[idx].body,
            opt,
        ) {
            any_changed = true;
        }
    }

    if !any_changed {
        return Ok(Arc::clone(local_module));
    }

    finalize_inlined_module(db, root, local_module, interner, local_funcs, opt)
}

fn inline_package_parallel(
    db: &dyn crate::Db,
    root: SourceRoot,
    local_module: &Arc<BcuModule>,
    declared_count: usize,
    opt: OptLevel,
) -> Result<Arc<BcuModule>, MirInternalError> {
    // Resolved before the workers start, so each of theirs resolves too.
    let mut interner = resolve_for_inlining(db, root, local_module)?;
    let worker_base = InternerCheckpoint {
        deps: local_module.dependencies.len(),
        files: local_module.files.len(),
        types: local_module.type_defs.len(),
        globals: local_module.globals.len(),
        funcs: local_module.funcs.len(),
    };
    let handles = worker_handles(db, declared_count);
    let num_workers = handles.len();

    let local_module_ref: &BcuModule = local_module;
    let mut worker_outputs: Vec<Vec<(usize, Option<bcu_mir::MirFunction>, ImportDelta)>> =
        (0..num_workers).map(|_| Vec::new()).collect();
    let mut worker_foreign_roots: Vec<Vec<SourceRoot>> =
        (0..num_workers).map(|_| Vec::new()).collect();
    let next_idx = AtomicUsize::new(0);

    rayon::scope(|s| {
        for ((handle, out), touched_roots) in handles
            .into_iter()
            .zip(worker_outputs.iter_mut())
            .zip(worker_foreign_roots.iter_mut())
        {
            let next_idx = &next_idx;
            s.spawn(move |_| {
                let first_idx = next_idx.fetch_add(1, Ordering::Relaxed);
                if first_idx >= declared_count {
                    return;
                }
                let worker_db: &dyn crate::Db = &*handle;
                salsa::attach_allow_change(worker_db, || {
                    let mut worker_interner =
                        ModuleInterner::from_module(worker_db, root, local_module_ref)
                            .unwrap_or_else(|e| unreachable!("this module resolved above: {e}"));
                    let cp = worker_interner.checkpoint();
                    debug_assert_eq!(cp, worker_base);
                    let mut foreign_resolvers: FxHashMap<
                        SourceRoot,
                        (&BcuModule, BcuResolver<'_, '_>),
                    > = FxHashMap::default();
                    let funcs = bcu_declared_functions(worker_db, root);
                    let local_funcs_slice = local_module_ref.funcs.locals();
                    let mut idx = first_idx;
                    loop {
                        let func_loc = funcs[idx];
                        let orig_body = &local_funcs_slice[idx].body;
                        let skip_inline = match &orig_body.kind {
                            bcu_mir::MirFunctionKind::Builtin { .. } => {
                                debug_assert!(
                                    orig_body.lambdas.is_empty(),
                                    "builtin MirFunction carries no child lambdas"
                                );
                                true
                            }
                            bcu_mir::MirFunctionKind::Bytecode(_) => {
                                crate::optimize::inline::traced(worker_db, func_loc)
                            }
                        };
                        if !skip_inline {
                            let mut body = orig_body.clone();
                            let changed = inline_one_func(
                                &mut worker_interner,
                                local_module_ref,
                                &mut foreign_resolvers,
                                idx,
                                func_loc,
                                &mut body,
                                opt,
                            );
                            let delta = worker_interner.drain_delta(cp);
                            if changed {
                                out.push((idx, Some(body), delta));
                            } else if !delta.is_empty() {
                                out.push((idx, None, delta));
                            }
                        }
                        idx = next_idx.fetch_add(1, Ordering::Relaxed);
                        if idx >= declared_count {
                            break;
                        }
                    }
                    touched_roots.extend(foreign_resolvers.keys().copied());
                });
            });
        }
    });

    // Record tracked Salsa dependencies on every foreign package whose local
    // `BcuModule` a worker read (all memo hits on the shared Salsa storage).
    let mut recorded_roots = rustc_hash::FxHashSet::default();
    for dep_root in worker_foreign_roots.into_iter().flatten() {
        if recorded_roots.insert(dep_root) {
            let _ = lower_package_local(db, dep_root, opt);
        }
    }

    let any_changed = worker_outputs
        .iter()
        .flatten()
        .any(|(_, body, _)| body.is_some());
    if !any_changed {
        return Ok(Arc::clone(local_module));
    }

    let mut updates: Vec<Option<(Option<bcu_mir::MirFunction>, ImportDelta)>> =
        (0..declared_count).map(|_| None).collect();
    for batch in worker_outputs {
        for (idx, body, delta) in batch {
            updates[idx] = Some((body, delta));
        }
    }

    let orig_locals = local_module.funcs.locals();
    let mut local_funcs = Vec::with_capacity(orig_locals.len());
    for (orig, update) in orig_locals[..declared_count].iter().zip(updates) {
        if let Some((opt_body, delta)) = update {
            let remap = interner.merge_delta(worker_base, delta);
            if let Some(mut body) = opt_body {
                if !remap.is_identity() {
                    remap_mir_function_in_place(&mut body, &remap);
                }
                local_funcs.push(LocalFunc {
                    key: orig.key.clone(),
                    file: orig.file,
                    body,
                    tags: orig.tags.clone(),
                });
                continue;
            }
        }
        local_funcs.push(orig.clone());
    }
    local_funcs.extend(orig_locals[declared_count..].iter().cloned());

    finalize_inlined_module(db, root, local_module, interner, local_funcs, opt)
}

fn finalize_inlined_module(
    db: &dyn crate::Db,
    root: SourceRoot,
    local_module: &BcuModule,
    interner: ModuleInterner<'_>,
    local_funcs: Vec<LocalFunc>,
    opt: OptLevel,
) -> Result<Arc<BcuModule>, MirInternalError> {
    // An inlined body brings what its own package references, so a route
    // can also come from the unit of the package the body was taken from.
    let dependencies = interner.deps.locators(
        db,
        |r| interface_digest(db, r),
        |r| {
            use baml_compiler2_hir_ty::package_interface::{edges_of_table, passed_on};
            let mut passed = passed_on(db, r).clone();
            if let Ok(unit) = lower_package_local(db, r, opt).as_ref() {
                passed.extend(edges_of_table(db, r, &unit.dependencies));
            }
            passed
        },
    );
    baml_bcu::BcuModuleTables {
        meta_digest: local_module.meta_digest,
        compiler_version: local_module.compiler_version.clone(),
        claimed_version: local_module.claimed_version.clone(),
        dependencies,
        files: interner.files,
        file_line_starts: interner.file_line_starts,
        foreign_file_owners: interner.foreign_file_owners,
        type_defs: SymbolTable::from_parts(
            local_module.type_defs.locals().to_vec(),
            interner.type_imports,
        ),
        globals: SymbolTable::from_parts(
            local_module.globals.locals().to_vec(),
            interner.global_imports,
        ),
        funcs: SymbolTable::from_parts(local_funcs, interner.func_imports),
        impl_rules: local_module.impl_rules.clone(),
        global_init_order: local_module.global_init_order.clone(),
        init_func: local_module.init_func,
        test_init: local_module.test_init,
        well_known_types: local_module.well_known_types.clone(),
    }
    .finish()
    .map(Arc::new)
    .map_err(|fault| not_deterministic(db, root, fault))
}
