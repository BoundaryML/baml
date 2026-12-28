//! BEP-105 Mandatory Step-1 `inline function` expansion and `.bmeta`
//! `InlineMirSection` export.
//!
//! Runs at **all** optimization levels (`-O0`, `-O1`, `-O2`) strictly BEFORE
//! heuristic `optimize/inline.rs` and `baml_mir_linker`:
//!
//! - Pre-flattens `inline -> inline` chains in callee-before-caller topological
//!   order while keeping `Rvalue::Site(_)` deferred.
//! - Packs exported `inline` bodies + minimal symbol tables into
//!   `BcuMeta::inline_mir` for single-hop parallel downstream expansion.
//! - Expands every direct call to any local or direct-dependency `inline`
//!   function into every non-`inline` function (and its nested lambdas),
//!   permanently locking in `Rvalue::Site(_)` to string/int constants and
//!   pinned `Rvalue::PackageConst(DepSlot::SELF)`.
//! - Drops standalone `.bcu` slots and imports for call-site-sensitive `inline`
//!   functions (`uses_call_site == true`) while keeping normal `.bcu` slots for
//!   ordinary `inline` functions (`uses_call_site == false`).

use std::collections::HashMap;

use baml_base::SourceRoot;
use baml_bcu::{
    BcuFileId, BcuMeta, BcuSpan, ExportedInline, ExportedType, FuncId, FuncKey, GlobalId,
    GlobalRef, InlineMirSection, LocalFunc, LocalTypeDef, TypeDefId, TypeDefRef,
    mir::{
        self as bcu_mir, BlockId, CellId, Constant, ImplRule, InlineCallee, InlineScope,
        InlineScopeId, Landing, Local, LocalDecl, MirFunction, MirFunctionBody, MirFunctionKind,
        Operand, Place, RealizedTy, RuntimeTy, Rvalue, SiteToken, Statement, StatementKind,
        SyntheticKind, Terminator, TyTemplate,
        visit::{FuncUse, GlobalUse, MirVisitorMut},
    },
};
use baml_compiler2_hir::{
    contributions::Definition,
    file_package::artifact_source_path,
    item_data::{MethodOwner, class_data, function_data, method_owner},
    loc::{DeclRef, FunctionLoc},
    package::package_items,
};
use baml_compiler2_hir_ty::{
    extern_loc::{FunctionRef, extern_function_row},
    inline_analysis::{function_is_inline, function_uses_call_site, package_inline_analysis},
    package_interface::{Roots, export_interface_ref, package_interface},
};
use baml_type::{
    DeclName, ParamTy, WireName,
    wire::{DepSlot, bind},
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{BcuLookup, ModuleInterner, ResolvedFunc, bcu_function_origin, intern::LocalFuncSpec};
use crate::{DeclRuntimeTy, OptLevel, lower::byte_offset_to_line_col, memory};

/// Controls how `Rvalue::Site(_)` is handled during Step-1 expansion.
enum SiteMode<'a> {
    /// Pre-flattening `inline -> inline`: keep every `Rvalue::Site(_)` deferred.
    Defer,
    /// Expanding into a non-`inline` caller: permanently lock in every
    /// `Rvalue::Site(_)` using the call site's span and enclosing function name.
    Materialize { caller_function_name: &'a str },
}

/// Pre-flattened local `inline` function kept in memory while expanding the
/// defining package.
#[derive(Clone)]
struct LocalInlineEntry {
    mir: MirFunction,
    display_name: String,
    def_file: Option<BcuFileId>,
    type_params: Vec<ParamTy>,
    uses_call_site: bool,
}

/// Build the serialized `(dep_roots, borsh(InlineMirSection))` payload for
/// `root`'s exported `inline function`s when exporting `.bmeta`.
pub fn export_inline_mir_for_bmeta(
    db: &dyn crate::Db,
    root: SourceRoot,
) -> Option<(Vec<SourceRoot>, Vec<u8>)> {
    let analysis = package_inline_analysis(db, root);
    if analysis.topo_order.is_empty() {
        return None;
    }

    let iface = package_interface(db, root);
    let pkg_items = package_items(db, root);

    // Walk `PackageInterface` in the exact deterministic row order used by
    // `assign_exported_inline_body_ids` (`rows.functions`, then `rows.types`
    // class `methods`).
    let mut exported_inline_locs: Vec<FunctionLoc<'_>> = Vec::new();
    for (ns, funcs) in &iface.functions {
        for (name, exp_fn) in funcs {
            if exp_fn.inline.is_some()
                && let Some(Definition::Function(loc)) = pkg_items.lookup_value(ns, name)
            {
                exported_inline_locs.push(loc);
            }
        }
    }
    for (ns, types) in &iface.types {
        for (name, exp_ty) in types {
            if let ExportedType::Class { methods, .. } = exp_ty
                && let Some(Definition::Class(class_loc)) = pkg_items.lookup_type(ns, name)
            {
                let cdata = class_data(db, class_loc);
                for exp_m in methods {
                    if exp_m.inline.is_some()
                        && let Some(&m_loc) = cdata
                            .methods
                            .iter()
                            .find(|&&m| function_data(db, m).name == exp_m.name)
                    {
                        exported_inline_locs.push(m_loc);
                    }
                }
            }
        }
    }
    if exported_inline_locs.is_empty() {
        return None;
    }

    let mut interner = ModuleInterner::new(db, root);
    let is_stdlib_root = baml_compiler2_hir::package::lang_roots(db)
        .package_of(root)
        .is_some();

    // Lower and pre-flatten all local `inline` functions in callee-before-caller order.
    let mut local_inlines: FxHashMap<FuncId, LocalInlineEntry> = FxHashMap::default();
    for &func_loc in &analysis.topo_order {
        let Some(&fid) = interner.local_func_by_loc.get(&func_loc) else {
            continue;
        };
        let Ok(mut mir) =
            crate::lower::lower_function_direct(db, &mut interner, fid, func_loc, OptLevel::Zero)
        else {
            continue;
        };
        let def_file = interner.intern_file(func_loc.file(db));
        let func_data = function_data(db, func_loc);
        mir.signature = Some(crate::signature::build_runtime_signature(
            db,
            func_loc,
            &mut interner,
        ));
        mir.origin = bcu_function_origin(
            is_stdlib_root,
            func_data.metadata.is_language_internal,
            func_data.metadata.origin,
        );

        // Pre-flatten `inline -> inline` calls keeping `Rvalue::Site(_)` deferred.
        let type_params = crate::dispatch::frame_params(db, Some(func_loc));
        let caller_generics: Vec<DeclRuntimeTy> = type_params
            .iter()
            .cloned()
            .map(DeclRuntimeTy::TypeVar)
            .collect();
        expand_mir_function(
            db,
            &mut interner,
            &local_inlines,
            &mut mir,
            &caller_generics,
            &SiteMode::Defer,
        );

        let display_name = crate::function_display_name(db, DeclRef::Source(func_loc));
        let uses_call_site = analysis.uses_call_site.contains(&func_loc);
        local_inlines.insert(
            fid,
            LocalInlineEntry {
                mir,
                display_name,
                def_file: Some(def_file),
                type_params,
                uses_call_site,
            },
        );
    }

    let mut exported_bodies: Vec<MirFunction> = Vec::with_capacity(exported_inline_locs.len());
    for func_loc in exported_inline_locs {
        let &fid = interner.local_func_by_loc.get(&func_loc)?;
        let entry = local_inlines.get(&fid)?;
        exported_bodies.push(entry.mir.clone());
    }

    let (dep_roots, section) = pack_inline_mir_section(root, &mut interner, exported_bodies);
    let bytes = borsh::to_vec(&section).expect("InlineMirSection always serializes");
    Some((dep_roots, bytes))
}

/// Mandatory Step-1 expansion over a package's lowered `LocalFunc`s (runs at
/// O0, O1, and O2 inside `build_package_local_inner`), followed by per-function
/// optimization at `opt` and compacting out call-site-sensitive `inline`
/// functions (`uses_call_site == true`).
#[expect(clippy::too_many_arguments)]
pub(super) fn expand_package_inline_calls<'db>(
    db: &'db dyn crate::Db,
    root: SourceRoot,
    interner: &mut ModuleInterner<'db>,
    local_funcs: &mut Vec<LocalFunc>,
    local_type_defs: &mut [LocalTypeDef],
    impl_rules: &mut [ImplRule],
    opt: OptLevel,
    _force_parallel: Option<bool>,
) {
    let analysis = package_inline_analysis(db, root);

    // 1. Pre-flatten all local `inline` functions in callee-before-caller order.
    let mut local_inlines: FxHashMap<FuncId, LocalInlineEntry> = FxHashMap::default();
    let mut local_inline_fids: FxHashSet<FuncId> = FxHashSet::default();
    let mut expanded_fids: FxHashSet<FuncId> = FxHashSet::default();
    for &func_loc in &analysis.topo_order {
        let Some(&fid) = interner.local_func_by_loc.get(&func_loc) else {
            continue;
        };
        local_inline_fids.insert(fid);
        let mut mir = local_funcs[fid.as_usize()].body.clone();
        let caller_generics: Vec<DeclRuntimeTy> = crate::dispatch::frame_params(db, Some(func_loc))
            .into_iter()
            .map(DeclRuntimeTy::TypeVar)
            .collect();
        if expand_mir_function(
            db,
            interner,
            &local_inlines,
            &mut mir,
            &caller_generics,
            &SiteMode::Defer,
        ) {
            expanded_fids.insert(fid);
        }
        let uses_call_site = analysis.uses_call_site.contains(&func_loc);
        // Ordinary `inline` functions (`uses_call_site == false`) stay in `.bcu`
        // for value captures; store their pre-flattened body directly (which has
        // zero remaining `inline` calls and zero `Rvalue::Site(_)`).
        if !uses_call_site {
            local_funcs[fid.as_usize()].body = mir.clone();
        }
        let display_name = crate::function_display_name(db, DeclRef::Source(func_loc));
        let def_file = local_funcs[fid.as_usize()].file;
        let type_params = crate::dispatch::frame_params(db, Some(func_loc));
        local_inlines.insert(
            fid,
            LocalInlineEntry {
                mir,
                display_name,
                def_file,
                type_params,
                uses_call_site,
            },
        );
    }

    // 2. Expand all `inline` calls (local and cross-package) in every
    //    non-`inline` local function (including `$init`, global initializers,
    //    and tag thunks), permanently locking in `Rvalue::Site(_)`.
    for (idx, lf) in local_funcs.iter_mut().enumerate() {
        let fid = FuncId::new(u32::try_from(idx).expect("funcs fit u32"));
        if local_inline_fids.contains(&fid) {
            continue;
        }
        let (caller_name, caller_generics): (String, Vec<DeclRuntimeTy>) =
            match interner.local_func_specs.get(idx) {
                Some(LocalFuncSpec::Declared(func_loc)) => (
                    crate::lower::definition_short_name(db, Definition::Function(*func_loc)),
                    crate::dispatch::frame_params(db, Some(*func_loc))
                        .into_iter()
                        .map(DeclRuntimeTy::TypeVar)
                        .collect(),
                ),
                _ => ("$init".to_owned(), Vec::new()),
            };
        let mut mir = std::mem::replace(
            &mut lf.body,
            MirFunction {
                arity: 0,
                span: None,
                kind: MirFunctionKind::Bytecode(MirFunctionBody {
                    blocks: Vec::new(),
                    entry: BlockId(0),
                    locals: Vec::new(),
                    captures: Vec::new(),
                }),
                lambdas: Vec::new(),
                synthetic: None,
                scoped_type_params: Vec::new(),
                layout: baml_type::CallLayout::default(),
                signature: None,
                origin: bcu_mir::FunctionOrigin::UserDefined,
                body_meta: None,
                trace_passthrough: false,
                has_trace_hook: false,
                inline_scopes: Vec::new(),
            },
        );
        if expand_mir_function(
            db,
            interner,
            &local_inlines,
            &mut mir,
            &caller_generics,
            &SiteMode::Materialize {
                caller_function_name: &caller_name,
            },
        ) {
            expanded_fids.insert(fid);
        }
        lf.body = mir;
    }

    // 2b. Run per-function optimization at `opt` AFTER Step-1 expansion (and
    //     BEFORE compacting slotless functions while `interner` tables are still
    //     1-to-1 with `local_funcs`) so expanded `inline` bodies and folded
    //     `IsOmitted` default-param branches are fully optimized at O1/O2 (and
    //     cleaned up / verified at O0 if expanded).
    for (idx, lf) in local_funcs.iter_mut().enumerate() {
        let fid = FuncId::new(u32::try_from(idx).expect("funcs fit u32"));
        if local_inlines
            .get(&fid)
            .is_some_and(|entry| entry.uses_call_site)
        {
            continue;
        }
        if opt == OptLevel::Zero && !expanded_fids.contains(&fid) {
            continue;
        }
        let spec_file = match interner.local_func_specs.get(idx) {
            Some(LocalFuncSpec::Declared(_)) => None,
            Some(LocalFuncSpec::GlobalInit { binding, .. }) => Some(binding.file(db)),
            Some(LocalFuncSpec::TagThunk { owner_decl, .. }) => Some(match owner_decl {
                super::intern::TagOwnerDecl::Class(c) => c.file(db),
                super::intern::TagOwnerDecl::Enum(e) => e.file(db),
            }),
            Some(LocalFuncSpec::PackageInit) | None => continue,
        };
        let callee = InlineCallee::Func(fid);
        if let Some(src_file) = spec_file {
            if let MirFunctionKind::Bytecode(body) = &mut lf.body.kind {
                crate::optimize::optimize_function_body(interner, body, opt, src_file);
            }
            for lambda in &mut lf.body.lambdas {
                let (kind, ordinal) = lambda.synthetic.unwrap_or_else(|| {
                    unreachable!(
                        "every child lambda in MirFunction::lambdas carries synthetic metadata"
                    )
                });
                let child_callee = InlineCallee::Synthetic {
                    parent: Box::new(callee.clone()),
                    kind,
                    ordinal,
                };
                crate::optimize::optimize_function_tree(interner, &child_callee, lambda, opt);
            }
            crate::optimize::verify_compiled(
                interner,
                crate::Subject::Function {
                    callee: &callee,
                    function: &lf.body,
                },
            );
        } else {
            crate::optimize::optimize_function_tree(interner, &callee, &mut lf.body, opt);
        }
    }

    // 3. Compact out call-site-sensitive `inline` functions (`uses_call_site == true`)
    //    from `local_funcs` AND `interner.func_imports` so they occupy no `.bcu`
    //    slot and leave zero unresolved imports for `baml_mir_linker`.
    compact_slotless_inline_funcs(
        db,
        interner,
        &local_inlines,
        local_funcs,
        local_type_defs,
        impl_rules,
    );
}

/// Expand all `inline` calls inside `func` and recursively inside its child
/// `lambdas`. Returns `true` if any `inline` call was expanded.
fn expand_mir_function<'db>(
    db: &'db dyn crate::Db,
    interner: &mut ModuleInterner<'db>,
    local_inlines: &FxHashMap<FuncId, LocalInlineEntry>,
    func: &mut MirFunction,
    caller_fixed_generics: &[DeclRuntimeTy],
    site_mode: &SiteMode<'_>,
) -> bool {
    let mut changed = false;

    // Expand inside child lambdas first (each lambda gets its own `#lambda_N`
    // function display name for `__FUNCTION__` and sees its own scoped type
    // bindings in addition to the enclosing fixed generics).
    for (idx, lambda) in func.lambdas.iter_mut().enumerate() {
        let child_mode_name;
        let child_mode = match site_mode {
            SiteMode::Defer => SiteMode::Defer,
            SiteMode::Materialize {
                caller_function_name,
            } => {
                let suffix = match lambda.synthetic {
                    Some((SyntheticKind::Tagged, ord)) => format!("#tagged_{ord}"),
                    Some((SyntheticKind::Lambda, ord)) => format!("#lambda_{ord}"),
                    None => format!("#lambda_{idx}"),
                };
                child_mode_name = format!("{caller_function_name}{suffix}");
                SiteMode::Materialize {
                    caller_function_name: &child_mode_name,
                }
            }
        };
        if expand_mir_function(
            db,
            interner,
            local_inlines,
            lambda,
            caller_fixed_generics,
            &child_mode,
        ) {
            changed = true;
        }
    }

    if !matches!(func.kind, MirFunctionKind::Bytecode(_)) {
        return changed;
    }
    let MirFunctionKind::Bytecode(mut body) = std::mem::replace(
        &mut func.kind,
        MirFunctionKind::Bytecode(MirFunctionBody {
            blocks: Vec::new(),
            entry: BlockId(0),
            locals: Vec::new(),
            captures: Vec::new(),
        }),
    ) else {
        unreachable!();
    };

    let mut block_idx = 0;
    while block_idx < body.blocks.len() {
        let inline_call = match &body.blocks[block_idx].terminator {
            Some(Terminator::Call {
                callee: Operand::Constant(Constant::Function(callee_fid)),
                ..
            }) => resolve_inline_callee(db, interner, local_inlines, *callee_fid),
            _ => None,
        };
        if let Some(callee) = inline_call {
            let mut caller_generics =
                Vec::with_capacity(caller_fixed_generics.len() + func.scoped_type_params.len());
            caller_generics.extend(caller_fixed_generics.iter().cloned());
            for &scoped_param in &func.scoped_type_params {
                caller_generics.push(DeclRuntimeTy::TypeVar(ParamTy::new(
                    scoped_param,
                    baml_base::Name::new("_"),
                )));
            }
            splice_inline_call(
                db,
                interner,
                &mut body,
                &mut func.lambdas,
                &mut func.inline_scopes,
                &mut func.scoped_type_params,
                caller_fixed_generics.len(),
                block_idx,
                callee,
                &caller_generics,
                site_mode,
            );
            changed = true;
            // Do NOT increment `block_idx` — the entry block's terminator is
            // now `Goto`, and any newly appended blocks will be visited in turn
            // (though pre-flattened bodies have zero remaining inline calls).
        }
        block_idx += 1;
    }

    func.kind = MirFunctionKind::Bytecode(body);
    changed
}

struct ResolvedInlineCallee {
    mir: MirFunction,
    callee: InlineCallee,
    type_params: Vec<ParamTy>,
}

fn callee_frame_params<'db>(db: &'db dyn crate::Db, func_ref: FunctionRef<'db>) -> Vec<ParamTy> {
    match func_ref {
        DeclRef::Source(loc) => crate::dispatch::frame_params(db, Some(loc)),
        DeclRef::External(ext) => {
            let mut params: Vec<ParamTy> =
                baml_compiler2_hir_ty::extern_loc::extern_owner_generics(db, ext)
                    .0
                    .into_owned();
            let row = extern_function_row(db, ext);
            params.extend(row.generic_params.iter().cloned());
            baml_type::RuntimeGenericLayout::new(&params)
                .params()
                .to_vec()
        }
    }
}

fn resolve_inline_callee<'db>(
    db: &'db dyn crate::Db,
    interner: &mut ModuleInterner<'db>,
    local_inlines: &FxHashMap<FuncId, LocalInlineEntry>,
    fid: FuncId,
) -> Option<ResolvedInlineCallee> {
    if let Some(local) = local_inlines.get(&fid) {
        return Some(ResolvedInlineCallee {
            mir: local.mir.clone(),
            callee: InlineCallee::Inline {
                name: local.display_name.clone(),
                file: local.def_file,
            },
            type_params: local.type_params.clone(),
        });
    }
    let ResolvedFunc::Function(func_ref) = interner.resolve_func(fid)? else {
        return None;
    };
    if !function_is_inline(db, func_ref) {
        return None;
    }

    let (dep_root, exported_inline, display_name) = lookup_foreign_inline_meta(db, func_ref)?;
    let dep_meta = export_interface_ref(db, dep_root);
    let body_idx = exported_inline.body.as_usize();
    let raw_mir = dep_meta.inline_mir.bodies.get(body_idx)?;
    let remapped = remap_inline_mir_function(db, dep_root, dep_meta, raw_mir, interner);
    let def_file = remapped.span.map(|s| s.file);
    let type_params = callee_frame_params(db, func_ref);
    Some(ResolvedInlineCallee {
        mir: remapped,
        callee: InlineCallee::Inline {
            name: display_name,
            file: def_file,
        },
        type_params,
    })
}

fn lookup_foreign_inline_meta<'db>(
    db: &'db dyn crate::Db,
    func_ref: FunctionRef<'db>,
) -> Option<(SourceRoot, ExportedInline, String)> {
    let display_name = crate::function_display_name(db, func_ref);
    match func_ref {
        DeclRef::Source(func_loc) => {
            let dep_root = func_loc.file(db).source_root(db);
            let dep_meta = export_interface_ref(db, dep_root);
            let fdata = function_data(db, func_loc);
            let pkg_info = baml_compiler2_hir::file_package::file_package(db, func_loc.file(db));
            let exp_inline = match method_owner(db, func_loc) {
                None => dep_meta
                    .rows
                    .functions
                    .get(&pkg_info.namespace_path)
                    .and_then(|ns| ns.get(&fdata.name))
                    .and_then(|f| f.inline),
                Some(MethodOwner::Class(class_loc)) => {
                    let cdata = class_data(db, class_loc);
                    let class_ns =
                        baml_compiler2_hir::file_package::file_package(db, class_loc.file(db))
                            .namespace_path;
                    dep_meta
                        .rows
                        .types
                        .get(&class_ns)
                        .and_then(|ns| ns.get(&cdata.name))
                        .and_then(|ty| match ty {
                            ExportedType::Class { methods, .. } => methods
                                .iter()
                                .find(|m| m.name == fdata.name)
                                .and_then(|m| m.inline),
                            _ => None,
                        })
                }
                _ => None,
            }?;
            Some((dep_root, exp_inline, display_name))
        }
        DeclRef::External(ext_fn) => {
            let dep_root = ext_fn.package(db);
            let row = extern_function_row(db, ext_fn);
            let exp_inline = row.inline?;
            Some((dep_root, exp_inline, display_name))
        }
    }
}

/// Splice `callee` into `caller_body.blocks[block_idx]`, handling:
/// - Default parameters (`OmittedArg` -> `IsOmitted`/`Take` folding)
/// - Generics (`TyTemplate::TypeArgRef` substitution + `LocalDecl::ty` substitution)
/// - `catch` / `defer` (`unwind`, `handling`, `landing`, `shielded`)
/// - Nested closures (`lambdas`, `FreshCell`, captured locals)
/// - `Await`, `Spawn`, I/O calls, suspending `HeapCall`
/// - `InlineScope` chaining
/// - `Rvalue::Site` materialization or deferral (including inside copied lambdas!)
#[expect(clippy::too_many_arguments)]
fn splice_inline_call<'db>(
    db: &'db dyn crate::Db,
    interner: &mut ModuleInterner<'db>,
    caller_body: &mut MirFunctionBody,
    caller_lambdas: &mut Vec<MirFunction>,
    caller_inline_scopes: &mut Vec<InlineScope>,
    caller_scoped_type_params: &mut Vec<u32>,
    caller_fixed_slots: usize,
    block_idx: usize,
    callee: ResolvedInlineCallee,
    caller_generics: &[DeclRuntimeTy],
    site_mode: &SiteMode<'_>,
) {
    let MirFunctionKind::Bytecode(callee_body) = callee.mir.kind else {
        return;
    };
    let callee_arity = callee.mir.arity;
    let callee_type_params = &callee.type_params;

    let (args, ntypeargs, has_trace, destination, target, call_unwind) =
        match caller_body.blocks[block_idx].terminator.take() {
            Some(Terminator::Call {
                args,
                ntypeargs,
                has_trace,
                destination,
                target,
                unwind,
                ..
            }) => (args, ntypeargs, has_trace, destination, target, unwind),
            other => {
                caller_body.blocks[block_idx].terminator = other;
                return;
            }
        };

    let call_block = &caller_body.blocks[block_idx];
    let call_span = call_block.terminator_span.or(call_block.span);
    let call_site_unwind = call_unwind.or(call_block.unwind);
    let call_site_handling = call_block.handling;
    let call_site_shielded = call_block.shielded;
    let call_site_inline = call_block.inline;

    // 1. Extract generic type-arg templates from `args[0..ntypeargs]`.
    let mut frame_templates: Vec<Option<TyTemplate>> = Vec::with_capacity(ntypeargs);
    let mut frame_decl_tys: Vec<Option<DeclRuntimeTy>> =
        vec![None; callee_type_params.len().max(ntypeargs)];
    for (slot, arg) in args.iter().take(ntypeargs).enumerate() {
        let found = find_load_type_template(caller_body, arg);
        let (tmpl, decl_ty) = match found {
            Some((template, scoped_ty)) => {
                let ty = match scoped_ty {
                    Some(ref rt) if !template.is_fully_concrete() => {
                        interner.resolve_runtime_ty(rt)
                    }
                    _ => interner
                        .resolve_template(&template)
                        .substitute_symbolic(caller_generics),
                };
                (Some(template), Some(ty))
            }
            None => (None, None),
        };
        frame_templates.push(tmpl);
        if slot < frame_decl_tys.len() {
            frame_decl_tys[slot] = decl_ty;
        }
    }
    let val_end = if has_trace {
        args.len().saturating_sub(1)
    } else {
        args.len()
    };
    let val_args = &args[ntypeargs..val_end];
    // For inherent methods on generic classes, bind class type params from `self`
    // if not already supplied in `args[0..ntypeargs]`.
    if !callee_type_params.is_empty()
        && let Some(receiver) = callee_body.locals.get(1)
        && receiver
            .name
            .as_ref()
            .is_some_and(|name| name.as_str() == "self")
        && let Some(Operand::Copy(Place::Local(passed)) | Operand::Move(Place::Local(passed))) =
            val_args.first()
    {
        let declared_self = interner.resolve_runtime_ty(&receiver.ty);
        let actual_self = interner.resolve_runtime_ty(&caller_body.locals[passed.0].ty);
        bind_type_params_from_receiver(
            &declared_self,
            &actual_self,
            callee_type_params,
            &mut frame_decl_tys,
        );
    }

    // 1b. Collect every `IntrinsicOp::BindType { slot, param }` in `callee_body`
    //     (a function's own `let type` bindings live in `BindType` statements,
    //     while `MirFunction::scoped_type_params` holds inherited bindings on
    //     lambdas) and allocate fresh slots & param IDs above every fixed slot,
    //     inherited scoped slot, and existing `BindType` slot in `caller_body`.
    let mut scoped_slot_remap: FxHashMap<u32, u32> = FxHashMap::default();
    let mut scoped_param_remap: FxHashMap<u32, u32> = FxHashMap::default();
    let mut caller_max_slot = caller_fixed_slots + caller_scoped_type_params.len();
    let mut next_scoped_index = caller_scoped_type_params
        .iter()
        .map(|&p| p & !baml_type::SCOPED_PARAM_BIT)
        .max()
        .map_or(0, |m| m + 1);
    let mut caller_slot_params: FxHashMap<u32, u32> = FxHashMap::default();
    for (offset, &param) in caller_scoped_type_params.iter().enumerate() {
        let slot = u32::try_from(caller_fixed_slots + offset).expect("type slot fits in u32");
        caller_slot_params.insert(slot, param);
    }
    for block in &caller_body.blocks {
        for stmt in &block.statements {
            if let StatementKind::Intrinsic {
                op: bcu_mir::IntrinsicOp::BindType { slot, param },
                ..
            } = stmt.kind
            {
                caller_max_slot = caller_max_slot.max(slot as usize + 1);
                next_scoped_index =
                    next_scoped_index.max((param & !baml_type::SCOPED_PARAM_BIT) + 1);
                caller_slot_params.insert(slot, param);
            }
        }
    }
    let callee_fixed_slots = callee_type_params.len();
    for (offset, &old_param) in callee.mir.scoped_type_params.iter().enumerate() {
        let old_slot = u32::try_from(callee_fixed_slots + offset).expect("type slot fits in u32");
        let new_slot = u32::try_from(caller_max_slot).expect("type slot fits in u32");
        caller_max_slot += 1;
        let new_param = baml_type::SCOPED_PARAM_BIT | next_scoped_index;
        next_scoped_index += 1;
        caller_scoped_type_params.push(new_param);
        caller_slot_params.insert(new_slot, new_param);
        scoped_slot_remap.insert(old_slot, new_slot);
        scoped_param_remap.insert(old_param, new_param);
    }
    for block in &callee_body.blocks {
        for stmt in &block.statements {
            if let StatementKind::Intrinsic {
                op: bcu_mir::IntrinsicOp::BindType { slot, param },
                ..
            } = stmt.kind
                && !scoped_slot_remap.contains_key(&slot)
            {
                let new_slot = u32::try_from(caller_max_slot).expect("type slot fits in u32");
                caller_max_slot += 1;
                let new_param = *scoped_param_remap.entry(param).or_insert_with(|| {
                    let p = baml_type::SCOPED_PARAM_BIT | next_scoped_index;
                    next_scoped_index += 1;
                    p
                });
                caller_slot_params.insert(new_slot, new_param);
                scoped_slot_remap.insert(slot, new_slot);
            }
        }
    }
    let has_type_args =
        !callee_type_params.is_empty() || ntypeargs > 0 || !scoped_slot_remap.is_empty();
    let callee_symbolic_args: Option<Vec<DeclRuntimeTy>> = (has_type_args
        && frame_decl_tys
            .iter()
            .any(|ty| ty.as_ref().is_some_and(has_scoped_param)))
    .then(|| {
        frame_decl_tys
            .iter()
            .enumerate()
            .map(|(i, ty)| {
                ty.clone().unwrap_or_else(|| {
                    callee_type_params
                        .get(i)
                        .cloned()
                        .map_or(DeclRuntimeTy::Unknown, DeclRuntimeTy::TypeVar)
                })
            })
            .collect()
    });
    let facts = baml_compiler2_hir_ty::facts::Facts::new(db, interner.root());

    // 2. Allocate fresh caller locals for every callee local `0..callee_body.locals.len()`.
    let mut local_map: Vec<Option<Local>> = Vec::with_capacity(callee_body.locals.len());
    let mut param_omitted: Vec<bool> = vec![false; callee_arity];
    for (idx, decl) in callee_body.locals.iter().enumerate() {
        let ty = if has_type_args {
            substitute_local_runtime_ty(
                db,
                interner,
                &facts,
                &decl.ty,
                callee_type_params,
                &frame_decl_tys,
                &scoped_param_remap,
            )
        } else {
            decl.ty.clone()
        };
        let is_param = idx >= 1 && idx <= callee_arity;
        if is_param {
            let param_idx = idx - 1;
            let omitted = match val_args.get(param_idx) {
                None | Some(Operand::Constant(Constant::OmittedArg)) => true,
                Some(_) => false,
            };
            param_omitted[param_idx] = omitted;
        }
        let checked_unknown = matches!(ty, RuntimeTy::Unknown)
            && (decl.checked_unknown || idx == 0 || !matches!(decl.ty, RuntimeTy::Unknown));
        let fresh = Local(caller_body.locals.len());
        caller_body.locals.push(LocalDecl {
            name: if idx == 0 { None } else { decl.name.clone() },
            ty,
            span: decl.span,
            scope_span: None,
            is_captured: decl.is_captured,
            maybe_omitted: false,
            checked_unknown,
        });
        local_map.push(Some(fresh));
    }
    let ret_local = local_map[0].expect("callee return local exists");

    // 3. Emit parameter binding assignments at the end of the call block.
    //    For captured parameters (`is_captured == true`), allocate a fresh cell
    //    (normally done by the callee's frame preamble) and store through it.
    for param_idx in 0..callee_arity {
        let dest_local = local_map[param_idx + 1].expect("param local exists");
        let is_captured = callee_body.locals[param_idx + 1].is_captured;
        if is_captured {
            caller_body.blocks[block_idx].statements.push(Statement {
                kind: StatementKind::FreshCell {
                    local: dest_local,
                    carry_value: false,
                },
                span: call_span,
            });
        }
        if !param_omitted[param_idx]
            && let Some(arg_op) = val_args.get(param_idx)
        {
            let dest_place = if is_captured {
                Place::Deref(CellId::Local(dest_local))
            } else {
                Place::Local(dest_local)
            };
            let value = crate::optimize::contract::move_into(
                interner,
                &facts,
                caller_body,
                &dest_place,
                arg_op.clone(),
            );
            caller_body.blocks[block_idx].statements.push(Statement {
                kind: StatementKind::Assign {
                    destination: dest_place,
                    value,
                },
                span: call_span,
            });
        }
    }

    // 4. Rebase callee's `inline_scopes` onto `caller_inline_scopes`.
    let outer_scope_id =
        InlineScopeId(u32::try_from(caller_inline_scopes.len()).expect("inline_scopes fit u32"));
    caller_inline_scopes.push(InlineScope {
        callee: callee.callee,
        call_span,
        parent: call_site_inline,
    });
    let inner_scope_base =
        u32::try_from(caller_inline_scopes.len()).expect("inline_scopes fit u32");
    for scope in &callee.mir.inline_scopes {
        caller_inline_scopes.push(InlineScope {
            callee: scope.callee.clone(),
            call_span: scope.call_span,
            parent: Some(
                scope
                    .parent
                    .map_or(outer_scope_id, |p| InlineScopeId(inner_scope_base + p.0)),
            ),
        });
    }

    // 5. Append callee's `lambdas` onto `caller_lambdas`, assigning fresh
    //    unique `synthetic` ordinals, applying generic/scoped substitution,
    //    and materializing site tokens recursively.
    let lambda_base = caller_lambdas.len();
    let mut next_lambda_ord = caller_lambdas
        .iter()
        .filter_map(|l| match l.synthetic {
            Some((SyntheticKind::Lambda, ord)) => Some(ord + 1),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    let mut next_tagged_ord = caller_lambdas
        .iter()
        .filter_map(|l| match l.synthetic {
            Some((SyntheticKind::Tagged, ord)) => Some(ord + 1),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    let caller_frame_len = caller_max_slot;
    for mut lam in callee.mir.lambdas {
        let kind = lam
            .synthetic
            .map_or(SyntheticKind::Lambda, |(kind, _)| kind);
        let ord = match kind {
            SyntheticKind::Lambda => {
                let o = next_lambda_ord;
                next_lambda_ord += 1;
                o
            }
            SyntheticKind::Tagged => {
                let o = next_tagged_ord;
                next_tagged_ord += 1;
                o
            }
        };
        lam.synthetic = Some((kind, ord));

        // Rebase any scoped type params inherited by or introduced inside the
        // lambda, keeping `lam.scoped_type_params` densely aligned by exact
        // frame slot order (`caller_fixed_slots + i`) including caller's own
        // `let type` bindings.
        let mut lam_slot_remap = scoped_slot_remap.clone();
        let mut lam_param_remap = scoped_param_remap.clone();
        let mut lam_slot_params = caller_slot_params.clone();
        let mut next_lam_slot = caller_frame_len;
        let mut next_lam_scoped_idx = next_scoped_index;
        if let MirFunctionKind::Bytecode(lam_body) = &lam.kind {
            for block in &lam_body.blocks {
                for stmt in &block.statements {
                    if let StatementKind::Intrinsic {
                        op: bcu_mir::IntrinsicOp::BindType { slot, param },
                        ..
                    } = stmt.kind
                        && !lam_slot_remap.contains_key(&slot)
                    {
                        let new_slot = u32::try_from(next_lam_slot).expect("type slot fits in u32");
                        next_lam_slot += 1;
                        let new_param = *lam_param_remap.entry(param).or_insert_with(|| {
                            let p = baml_type::SCOPED_PARAM_BIT | next_lam_scoped_idx;
                            next_lam_scoped_idx += 1;
                            p
                        });
                        lam_slot_remap.insert(slot, new_slot);
                        lam_slot_params.insert(new_slot, new_param);
                    }
                }
            }
        }
        lam.scoped_type_params = (caller_fixed_slots..caller_frame_len)
            .map(|slot| {
                let s = u32::try_from(slot).expect("type slot fits in u32");
                lam_slot_params
                    .get(&s)
                    .copied()
                    .unwrap_or(baml_type::SCOPED_PARAM_BIT | s)
            })
            .collect();

        if has_type_args
            || !lam_slot_remap.is_empty()
            || !lam_param_remap.is_empty()
            || !lam.lambdas.is_empty()
        {
            substitute_mir_function_types(
                db,
                interner,
                &facts,
                &mut lam,
                &frame_templates,
                callee_type_params,
                &frame_decl_tys,
                callee_symbolic_args.as_deref(),
                &lam_slot_remap,
                &lam_param_remap,
                &lam_slot_params,
                caller_fixed_slots,
                next_lam_slot,
                next_lam_scoped_idx,
            );
        }
        if let SiteMode::Materialize {
            caller_function_name,
        } = site_mode
        {
            materialize_sites_in_function(db, interner, &mut lam, call_span, caller_function_name);
        }
        caller_lambdas.push(lam);
    }

    // 6. Splice callee's basic blocks onto `caller_body.blocks`.
    let block_base = caller_body.blocks.len();
    for src in &callee_body.blocks {
        let mut block = src.clone();
        block.id = BlockId(block_base + src.id.0);
        block.unwind = src
            .unwind
            .map(|b| BlockId(block_base + b.0))
            .or(call_site_unwind);
        block.handling = src
            .handling
            .map(|b| BlockId(block_base + b.0))
            .or(call_site_handling);
        block.landing = src.landing.map(|l| Landing {
            error_local: local_map[l.error_local.0].unwrap_or(l.error_local),
            context_local: local_map[l.context_local.0].unwrap_or(l.context_local),
        });
        block.shielded = src.shielded || call_site_shielded;
        block.inline = Some(
            src.inline
                .map_or(outer_scope_id, |s| InlineScopeId(inner_scope_base + s.0)),
        );
        block
            .statements
            .retain(|stmt| !stmt.kind.is_hidden_trace_hook());

        let mut folded_omitted_local: Option<(Local, bool)> = None;
        for stmt in &mut block.statements {
            // Fold `IsOmitted` / `Take` on callee parameters BEFORE local remapping.
            if let StatementKind::Assign {
                destination: dest_place,
                value,
            } = &mut stmt.kind
            {
                match value {
                    Rvalue::IsOmitted(Place::Local(p)) => {
                        let omitted =
                            p.0.checked_sub(1)
                                .and_then(|idx| param_omitted.get(idx).copied())
                                .unwrap_or(true);
                        if let Place::Local(test_local) = *dest_place {
                            folded_omitted_local = Some((test_local, omitted));
                        }
                        *value = Rvalue::Use(Operand::Constant(Constant::Bool(omitted)));
                    }
                    Rvalue::Take(place) => {
                        *value = Rvalue::Use(Operand::Copy(place.clone()));
                    }
                    _ => {}
                }
            }

            // Rebase direct child `MakeClosure` indices into `caller_lambdas`
            // and align its forwarded type-arg templates to the caller's frame
            // slots (matching the substituted child lambda's frame!).
            if let StatementKind::Assign {
                value:
                    Rvalue::MakeClosure {
                        lambda_idx,
                        type_arg_templates,
                        ..
                    },
                ..
            } = &mut stmt.kind
            {
                *lambda_idx += lambda_base;
                *type_arg_templates = (0..caller_frame_len)
                    .map(|s| TyTemplate::TypeArgRef(u32::try_from(s).expect("slot fits u32")))
                    .collect();
            }

            // Materialize `Rvalue::Site(_)` if locking in at a non-inline caller.
            if let SiteMode::Materialize {
                caller_function_name,
            } = site_mode
                && let StatementKind::Assign { value, .. } = &mut stmt.kind
                && let Rvalue::Site(token) = *value
            {
                *value =
                    materialize_site_rvalue(db, interner, token, call_span, caller_function_name);
            }

            // Remap all callee locals into caller locals.
            crate::optimize::rewrite_locals_in_statement(stmt, &local_map);

            // Rebase `BindType` slot/param and substitute generic type templates.
            if let StatementKind::Intrinsic {
                op: bcu_mir::IntrinsicOp::BindType { slot, param },
                ..
            } = &mut stmt.kind
            {
                if let Some(&new_slot) = scoped_slot_remap.get(slot) {
                    *slot = new_slot;
                }
                if let Some(&new_param) = scoped_param_remap.get(param) {
                    *param = new_param;
                }
            }
            if has_type_args {
                substitute_statement_templates(
                    db,
                    interner,
                    &facts,
                    &mut stmt.kind,
                    &frame_templates,
                    callee_type_params,
                    &frame_decl_tys,
                    callee_symbolic_args.as_deref(),
                    &scoped_slot_remap,
                    &scoped_param_remap,
                );
            }
        }

        // Remap locals, templates, and block targets in the terminator.
        let mut emitted_return_assign = false;
        if let Some(term) = block.terminator.as_mut() {
            // Fold the default-param `Branch` immediately so the dead branch
            // (`passed_block` when omitted or `default_block` when provided)
            // is unreachable even at `-O0`.
            if let Some((test_local, omitted)) = folded_omitted_local
                && let Terminator::Branch {
                    condition:
                        Operand::Copy(Place::Local(cond_local))
                        | Operand::Move(Place::Local(cond_local)),
                    then_block,
                    else_block,
                } = term
                && *cond_local == test_local
            {
                let chosen = if omitted { *then_block } else { *else_block };
                *term = Terminator::Goto { target: chosen };
            }
            crate::optimize::rewrite_locals_in_terminator(term, &local_map);
            if has_type_args {
                memory::for_each_terminator_template_mut(term, &mut |tmpl| {
                    substitute_template(tmpl, &frame_templates, &scoped_slot_remap);
                });
            }
            match term {
                Terminator::Return => {
                    emitted_return_assign = true;
                    *term = Terminator::Goto { target };
                }
                other => {
                    rebase_terminator_blocks(other, block_base, block.unwind);
                }
            }
        }
        if emitted_return_assign {
            let ret_value = crate::optimize::contract::move_into(
                interner,
                &facts,
                caller_body,
                &destination,
                Operand::Move(Place::Local(ret_local)),
            );
            block.statements.push(Statement {
                kind: StatementKind::Assign {
                    destination: destination.clone(),
                    value: ret_value,
                },
                span: call_span,
            });
        }
        caller_body.blocks.push(block);
    }

    // 7. Wire the call block into the callee's entry block.
    let callee_entry = BlockId(block_base + callee_body.entry.0);
    caller_body.blocks[block_idx].terminator = Some(Terminator::Goto {
        target: callee_entry,
    });
}

fn rebase_terminator_blocks(
    term: &mut Terminator,
    block_base: usize,
    call_site_unwind: Option<BlockId>,
) {
    let rebase = |b: &mut BlockId| b.0 += block_base;
    let rebase_unwind = |u: &mut Option<BlockId>| {
        *u = u.map(|b| BlockId(b.0 + block_base)).or(call_site_unwind);
    };
    match term {
        Terminator::Goto { target } => rebase(target),
        Terminator::Branch {
            then_block,
            else_block,
            ..
        }
        | Terminator::NarrowBind {
            then_block,
            else_block,
            ..
        } => {
            rebase(then_block);
            rebase(else_block);
        }
        Terminator::Switch {
            arms, otherwise, ..
        } => {
            for (_, b) in arms {
                rebase(b);
            }
            rebase(otherwise);
        }
        Terminator::Call { target, unwind, .. }
        | Terminator::CallValue { target, unwind, .. }
        | Terminator::VirtualCall { target, unwind, .. }
        | Terminator::Await { target, unwind, .. }
        | Terminator::HeapCall { target, unwind, .. } => {
            rebase(target);
            rebase_unwind(unwind);
        }
        Terminator::Spawn { resume, .. } => rebase(resume),
        Terminator::Return
        | Terminator::Unreachable
        | Terminator::Throw { .. }
        | Terminator::Rethrow { .. } => {}
    }
}

fn find_load_type_template(
    body: &MirFunctionBody,
    operand: &Operand,
) -> Option<(TyTemplate, Option<RuntimeTy>)> {
    let (Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local))) = operand else {
        return None;
    };
    for block in &body.blocks {
        for stmt in &block.statements {
            if let StatementKind::Assign {
                destination: Place::Local(dest),
                value:
                    Rvalue::LoadType {
                        template,
                        scoped_ty,
                    },
            } = &stmt.kind
                && dest == local
            {
                return Some((template.clone(), scoped_ty.as_deref().cloned()));
            }
        }
    }
    None
}

fn has_scoped_param(ty: &DeclRuntimeTy) -> bool {
    let mut found = false;
    let _ = ty.map_children(&mut |child| {
        if has_scoped_param(child) {
            found = true;
        }
        child.clone()
    });
    found || matches!(ty, DeclRuntimeTy::TypeVar(p) if p.is_scoped())
}

fn substitute_template(
    template: &mut TyTemplate,
    frame: &[Option<TyTemplate>],
    scoped_slot_remap: &FxHashMap<u32, u32>,
) {
    template.replace_type_arg_refs(&mut |slot| {
        if let Some(replacement) = frame.get(slot as usize).and_then(Clone::clone) {
            replacement
        } else if let Some(&new_slot) = scoped_slot_remap.get(&slot) {
            TyTemplate::TypeArgRef(new_slot)
        } else {
            TyTemplate::TypeArgRef(slot)
        }
    });
}

#[expect(clippy::too_many_arguments)]
fn substitute_statement_templates<'db>(
    db: &'db dyn crate::Db,
    interner: &mut ModuleInterner<'db>,
    facts: &baml_compiler2_hir_ty::facts::Facts<'_>,
    kind: &mut StatementKind,
    frame: &[Option<TyTemplate>],
    callee_params: &[ParamTy],
    frame_decl_tys: &[Option<DeclRuntimeTy>],
    callee_symbolic_args: Option<&[DeclRuntimeTy]>,
    scoped_slot_remap: &FxHashMap<u32, u32>,
    scoped_param_remap: &FxHashMap<u32, u32>,
) {
    if let StatementKind::Assign {
        value: Rvalue::LoadType {
            template,
            scoped_ty,
        },
        ..
    } = kind
    {
        let existing_scoped = scoped_ty.as_deref().map(|rt| {
            Box::new(substitute_local_runtime_ty(
                db,
                interner,
                facts,
                rt,
                callee_params,
                frame_decl_tys,
                scoped_param_remap,
            ))
        });
        let derived_scoped = if existing_scoped.is_none() {
            callee_symbolic_args.and_then(|sym_args| {
                let sym = interner
                    .resolve_template(template)
                    .substitute_symbolic(sym_args);
                has_scoped_param(&sym).then(|| Box::new(interner.intern_runtime_ty(&sym)))
            })
        } else {
            None
        };
        substitute_template(template, frame, scoped_slot_remap);
        if template.is_fully_concrete() {
            *scoped_ty = None;
        } else if let Some(rt) = existing_scoped.or(derived_scoped) {
            *scoped_ty = Some(rt);
        }
    } else if !matches!(
        kind,
        StatementKind::Assign {
            value: Rvalue::MakeClosure { .. },
            ..
        }
    ) {
        memory::for_each_statement_template_mut(kind, &mut |tmpl| {
            substitute_template(tmpl, frame, scoped_slot_remap);
        });
    }
}

fn bind_type_params_from_receiver(
    declared: &DeclRuntimeTy,
    actual: &DeclRuntimeTy,
    params: &[ParamTy],
    args: &mut [Option<DeclRuntimeTy>],
) {
    if let DeclRuntimeTy::TypeVar(param) = declared {
        if let Some(slot) = params.iter().position(|c| c == param)
            && args[slot].is_none()
        {
            args[slot] = Some(actual.clone());
        }
        return;
    }
    match (declared, actual) {
        (DeclRuntimeTy::Class(dc, dargs), DeclRuntimeTy::Class(ac, aargs))
            if dc == ac && dargs.len() == aargs.len() =>
        {
            for (d, a) in dargs.iter().zip(aargs) {
                bind_type_params_from_receiver(d, a, params, args);
            }
        }
        (DeclRuntimeTy::List(de), DeclRuntimeTy::List(ae)) => {
            bind_type_params_from_receiver(de, ae, params, args);
        }
        (DeclRuntimeTy::Map { key: dk, value: dv }, DeclRuntimeTy::Map { key: ak, value: av }) => {
            bind_type_params_from_receiver(dk, ak, params, args);
            bind_type_params_from_receiver(dv, av, params, args);
        }
        (DeclRuntimeTy::Tuple(ds), DeclRuntimeTy::Tuple(as_)) if ds.len() == as_.len() => {
            for (d, a) in ds.iter().zip(as_) {
                bind_type_params_from_receiver(d, a, params, args);
            }
        }
        _ => {}
    }
}

fn substitute_decl_runtime_ty(
    db: &dyn crate::Db,
    runtime: crate::RuntimeLowering<'_>,
    facts: &baml_compiler2_hir_ty::facts::Facts<'_>,
    ty: &DeclRuntimeTy,
    params: &[ParamTy],
    args: &[Option<DeclRuntimeTy>],
    scoped_param_remap: &FxHashMap<u32, u32>,
) -> DeclRuntimeTy {
    match ty {
        DeclRuntimeTy::TypeVar(param) => {
            if param.is_scoped()
                && let Some(&new_param) = scoped_param_remap.get(&param.index())
            {
                return DeclRuntimeTy::TypeVar(ParamTy::new(new_param, param.name().clone()));
            }
            params
                .iter()
                .position(|candidate| candidate == param)
                .and_then(|slot| args.get(slot).and_then(Clone::clone))
                .unwrap_or_else(|| ty.clone())
        }
        DeclRuntimeTy::Union(members) => crate::ir::union_of(
            facts,
            members.iter().map(|m| {
                substitute_decl_runtime_ty(db, runtime, facts, m, params, args, scoped_param_remap)
            }),
        ),
        DeclRuntimeTy::AssociatedTypeProjection { .. } => {
            let substituted = ty.map_children(&mut |child| {
                substitute_decl_runtime_ty(
                    db,
                    runtime,
                    facts,
                    child,
                    params,
                    args,
                    scoped_param_remap,
                )
            });
            let reduced = baml_compiler2_hir_ty::package_interface::reduce_ground_projections(
                db,
                &baml_type::Ty::from(&substituted),
                8,
            );
            baml_type::lower_to_runtime(&reduced, runtime.aliases).unwrap_or(substituted)
        }
        _ => ty.map_children(&mut |child| {
            substitute_decl_runtime_ty(db, runtime, facts, child, params, args, scoped_param_remap)
        }),
    }
}

fn substitute_local_runtime_ty<'db>(
    db: &'db dyn crate::Db,
    interner: &mut ModuleInterner<'db>,
    facts: &baml_compiler2_hir_ty::facts::Facts<'_>,
    ty: &RuntimeTy,
    callee_params: &[ParamTy],
    frame_decl_tys: &[Option<DeclRuntimeTy>],
    scoped_param_remap: &FxHashMap<u32, u32>,
) -> RuntimeTy {
    let resolved = interner.resolve_runtime_ty(ty);
    let runtime = crate::RuntimeLowering::of(db, interner.root());
    let substituted = crate::ir::normal_ty(
        facts,
        &substitute_decl_runtime_ty(
            db,
            runtime,
            facts,
            &resolved,
            callee_params,
            frame_decl_tys,
            scoped_param_remap,
        ),
    );
    interner.intern_runtime_ty(&substituted)
}

#[expect(clippy::too_many_arguments)]
fn substitute_mir_function_types<'db>(
    db: &'db dyn crate::Db,
    interner: &mut ModuleInterner<'db>,
    facts: &baml_compiler2_hir_ty::facts::Facts<'_>,
    func: &mut MirFunction,
    frame_templates: &[Option<TyTemplate>],
    callee_params: &[ParamTy],
    frame_decl_tys: &[Option<DeclRuntimeTy>],
    callee_symbolic_args: Option<&[DeclRuntimeTy]>,
    scoped_slot_remap: &FxHashMap<u32, u32>,
    scoped_param_remap: &FxHashMap<u32, u32>,
    slot_params: &FxHashMap<u32, u32>,
    caller_fixed_slots: usize,
    frame_len: usize,
    next_scoped_idx: u32,
) {
    if let MirFunctionKind::Bytecode(body) = &mut func.kind {
        for decl in &mut body.locals {
            decl.ty = substitute_local_runtime_ty(
                db,
                interner,
                facts,
                &decl.ty,
                callee_params,
                frame_decl_tys,
                scoped_param_remap,
            );
        }
        for cap in &mut body.captures {
            if let Some(ty) = cap.as_mut() {
                *ty = substitute_local_runtime_ty(
                    db,
                    interner,
                    facts,
                    ty,
                    callee_params,
                    frame_decl_tys,
                    scoped_param_remap,
                );
            }
        }
        for block in &mut body.blocks {
            for stmt in &mut block.statements {
                if let StatementKind::Intrinsic {
                    op: bcu_mir::IntrinsicOp::BindType { slot, param },
                    ..
                } = &mut stmt.kind
                {
                    if let Some(&new_slot) = scoped_slot_remap.get(slot) {
                        *slot = new_slot;
                    }
                    if let Some(&new_param) = scoped_param_remap.get(param) {
                        *param = new_param;
                    }
                }
                if let StatementKind::Assign {
                    value:
                        Rvalue::MakeClosure {
                            type_arg_templates, ..
                        },
                    ..
                } = &mut stmt.kind
                {
                    *type_arg_templates = (0..frame_len)
                        .map(|s| TyTemplate::TypeArgRef(u32::try_from(s).expect("slot fits u32")))
                        .collect();
                } else {
                    substitute_statement_templates(
                        db,
                        interner,
                        facts,
                        &mut stmt.kind,
                        frame_templates,
                        callee_params,
                        frame_decl_tys,
                        callee_symbolic_args,
                        scoped_slot_remap,
                        scoped_param_remap,
                    );
                }
            }
            if let Some(term) = block.terminator.as_mut() {
                memory::for_each_terminator_template_mut(term, &mut |tmpl| {
                    substitute_template(tmpl, frame_templates, scoped_slot_remap);
                });
            }
        }
    }
    if let Some(sig) = &mut func.signature {
        for ty in &mut sig.param_types {
            substitute_template(ty, frame_templates, scoped_slot_remap);
        }
        substitute_template(&mut sig.return_type, frame_templates, scoped_slot_remap);
        substitute_template(&mut sig.throws_type, frame_templates, scoped_slot_remap);
    }
    for lam in &mut func.lambdas {
        let mut inner_slot_remap = scoped_slot_remap.clone();
        let mut inner_param_remap = scoped_param_remap.clone();
        let mut inner_slot_params = slot_params.clone();
        let mut inner_next_slot = frame_len;
        let mut inner_next_scoped = next_scoped_idx;
        if let MirFunctionKind::Bytecode(lam_body) = &lam.kind {
            for block in &lam_body.blocks {
                for stmt in &block.statements {
                    if let StatementKind::Intrinsic {
                        op: bcu_mir::IntrinsicOp::BindType { slot, param },
                        ..
                    } = stmt.kind
                        && !inner_slot_remap.contains_key(&slot)
                    {
                        let new_slot =
                            u32::try_from(inner_next_slot).expect("type slot fits in u32");
                        inner_next_slot += 1;
                        let new_param = *inner_param_remap.entry(param).or_insert_with(|| {
                            let p = baml_type::SCOPED_PARAM_BIT | inner_next_scoped;
                            inner_next_scoped += 1;
                            p
                        });
                        inner_slot_remap.insert(slot, new_slot);
                        inner_slot_params.insert(new_slot, new_param);
                    }
                }
            }
        }
        lam.scoped_type_params = (caller_fixed_slots..frame_len)
            .map(|slot| {
                let s = u32::try_from(slot).expect("type slot fits in u32");
                inner_slot_params
                    .get(&s)
                    .copied()
                    .unwrap_or(baml_type::SCOPED_PARAM_BIT | s)
            })
            .collect();
        substitute_mir_function_types(
            db,
            interner,
            facts,
            lam,
            frame_templates,
            callee_params,
            frame_decl_tys,
            callee_symbolic_args,
            &inner_slot_remap,
            &inner_param_remap,
            &inner_slot_params,
            caller_fixed_slots,
            inner_next_slot,
            inner_next_scoped,
        );
    }
}

fn materialize_sites_in_function<'db>(
    db: &'db dyn crate::Db,
    interner: &ModuleInterner<'db>,
    func: &mut MirFunction,
    call_span: Option<BcuSpan>,
    caller_function_name: &str,
) {
    if let MirFunctionKind::Bytecode(body) = &mut func.kind {
        for block in &mut body.blocks {
            for stmt in &mut block.statements {
                if let StatementKind::Assign { value, .. } = &mut stmt.kind
                    && let Rvalue::Site(token) = *value
                {
                    *value = materialize_site_rvalue(
                        db,
                        interner,
                        token,
                        call_span,
                        caller_function_name,
                    );
                }
            }
        }
    }
    for lam in &mut func.lambdas {
        materialize_sites_in_function(db, interner, lam, call_span, caller_function_name);
    }
}

fn materialize_site_rvalue<'db>(
    db: &'db dyn crate::Db,
    interner: &ModuleInterner<'db>,
    token: SiteToken,
    call_span: Option<BcuSpan>,
    caller_function_name: &str,
) -> Rvalue {
    match token {
        SiteToken::File => {
            let path = call_span
                .and_then(|s| interner.files.get(s.file.as_usize()))
                .cloned()
                .unwrap_or_default();
            Rvalue::Use(Operand::Constant(Constant::String(path)))
        }
        SiteToken::Line | SiteToken::Column => {
            let (line, col) = match call_span {
                Some(span) => {
                    if let Some(Some(sf)) = interner.file_sources.get(span.file.as_usize()) {
                        byte_offset_to_line_col(sf.text(db), span.start as usize)
                    } else if let Some(line_starts) =
                        interner.file_line_starts.get(span.file.as_usize())
                    {
                        let line_idx = match line_starts.binary_search(&span.start) {
                            Ok(i) => i,
                            Err(i) => i.saturating_sub(1),
                        };
                        let line_start = line_starts.get(line_idx).copied().unwrap_or(0);
                        (
                            i64::try_from(line_idx + 1).unwrap_or(i64::MAX),
                            i64::from(span.start.saturating_sub(line_start)) + 1,
                        )
                    } else {
                        (1, 1)
                    }
                }
                None => (1, 1),
            };
            let val = if matches!(token, SiteToken::Line) {
                line
            } else {
                col
            };
            Rvalue::Use(Operand::Constant(Constant::Int(val)))
        }
        SiteToken::Function => Rvalue::Use(Operand::Constant(Constant::String(
            caller_function_name.to_owned(),
        ))),
        SiteToken::Package => Rvalue::PackageConst(DepSlot::SELF),
    }
}

/// Remap a `MirFunction` from `dep_meta.inline_mir` into `dst`'s `ModuleInterner`.
fn remap_inline_mir_function<'db>(
    db: &'db dyn crate::Db,
    dep_root: SourceRoot,
    dep_meta: &BcuMeta,
    raw: &MirFunction,
    dst: &mut ModuleInterner<'db>,
) -> MirFunction {
    let section = &dep_meta.inline_mir;
    let bound_roots: Vec<SourceRoot> = bind(&Roots(db), dep_root, &dep_meta.dependencies)
        .unwrap_or_else(|err| {
            panic!(
                "expand_inline: failed to bind `{}` dependencies: {err}",
                baml_compiler2_hir::package::package_label(db, dep_root)
            )
        });
    let dep_root_at = |slot: DepSlot| -> SourceRoot {
        bound_roots
            .get(slot.0 as usize)
            .copied()
            .unwrap_or(dep_root)
    };

    // 1. Remap DepSlots.
    let dep_slot_map: Vec<DepSlot> = bound_roots
        .iter()
        .map(|&r| dst.intern_dep_slot(r))
        .collect();

    // 2. Remap files (preferring existing SourceFile when owner has sources,
    //    falling back to `intern_foreign_file_entry` for served `.bmeta` deps).
    let mut owner_by_file: FxHashMap<usize, SourceRoot> = FxHashMap::default();
    for &(fid, slot) in &section.foreign_file_owners {
        owner_by_file.insert(fid.as_usize(), dep_root_at(slot));
    }
    let mut file_map: Vec<BcuFileId> = Vec::with_capacity(section.files.len());
    for (idx, rel_path) in section.files.iter().enumerate() {
        let owner = owner_by_file.get(&idx).copied().unwrap_or(dep_root);
        let source_file = owner
            .files(db)
            .iter()
            .copied()
            .find(|&sf| artifact_source_path(db, sf) == *rel_path);
        let mapped = if let Some(sf) = source_file {
            dst.intern_file(sf)
        } else {
            let line_starts = section
                .file_line_starts
                .get(idx)
                .cloned()
                .unwrap_or_else(|| vec![0]);
            dst.intern_foreign_file_entry(owner, rel_path.clone(), line_starts)
        };
        file_map.push(mapped);
    }

    // 3. Remap type_defs.
    let type_map: Vec<TypeDefId> = section
        .type_defs
        .iter()
        .map(|td| {
            let wn = td.wire_name();
            let decl = DeclName::in_root(
                dep_root_at(wn.slot()),
                wn.namespace().clone(),
                wn.name().clone(),
            );
            dst.intern_type_def(&decl)
        })
        .collect();

    // 4. Remap globals.
    let global_map: Vec<GlobalId> = section
        .globals
        .iter()
        .map(|g| {
            let wn = g.wire_name();
            let decl = DeclName::in_root(
                dep_root_at(wn.slot()),
                wn.namespace().clone(),
                wn.name().clone(),
            );
            dst.intern_global_decl(&decl)
        })
        .collect();

    // 5. Remap funcs.
    let mut fk_remap = FuncKeyRemap {
        dep_slots: &dep_slot_map,
        types: &type_map,
        globals: &global_map,
    };
    let func_map: Vec<FuncId> = section
        .funcs
        .iter()
        .map(|key| {
            let mut remapped_key = key.clone();
            fk_remap.visit_func_key(&mut remapped_key);
            dst.intern_remapped_func_key(remapped_key)
        })
        .collect();

    // 6. Remap the MirFunction itself.
    let mut cloned = raw.clone();
    let mut remapper = FullRemap {
        dep_slots: &dep_slot_map,
        files: &file_map,
        types: &type_map,
        globals: &global_map,
        funcs: &func_map,
    };
    remapper.visit_function(&mut cloned);
    cloned
}

struct FuncKeyRemap<'a> {
    dep_slots: &'a [DepSlot],
    types: &'a [TypeDefId],
    globals: &'a [GlobalId],
}

impl MirVisitorMut for FuncKeyRemap<'_> {
    fn visit_type_def(&mut self, id: &mut TypeDefId) {
        *id = self.types[id.as_usize()];
    }
    fn visit_global(&mut self, id: &mut GlobalId, _use: GlobalUse) {
        *id = self.globals[id.as_usize()];
    }
    fn visit_runtime_ty(&mut self, ty: &mut RuntimeTy) {
        *ty = ty.map_heads(&mut |head| self.types[head.as_usize()]);
    }
    fn visit_realized_ty(&mut self, ty: &mut RealizedTy) {
        *ty = ty.map_heads(&mut |head| self.types[head.as_usize()]);
    }
    fn visit_template(&mut self, ty: &mut TyTemplate) {
        *ty = ty.map_heads(&mut |head| self.types[head.as_usize()]);
    }
    fn visit_func_key(&mut self, key: &mut FuncKey) {
        match key {
            FuncKey::Free(wn) => {
                *wn = wn.map_key(|s| self.dep_slots[s.0 as usize]);
            }
            FuncKey::ImplMethod { slot, .. } => {
                *slot = self.dep_slots[slot.0 as usize];
            }
            _ => {}
        }
        self.super_func_key(key);
    }
}

struct FullRemap<'a> {
    dep_slots: &'a [DepSlot],
    files: &'a [BcuFileId],
    types: &'a [TypeDefId],
    globals: &'a [GlobalId],
    funcs: &'a [FuncId],
}

impl MirVisitorMut for FullRemap<'_> {
    fn visit_file(&mut self, id: &mut BcuFileId) {
        *id = self.files[id.as_usize()];
    }
    fn visit_type_def(&mut self, id: &mut TypeDefId) {
        *id = self.types[id.as_usize()];
    }
    fn visit_global(&mut self, id: &mut GlobalId, _use: GlobalUse) {
        *id = self.globals[id.as_usize()];
    }
    fn visit_func(&mut self, id: &mut FuncId, _use: FuncUse) {
        *id = self.funcs[id.as_usize()];
    }
    fn visit_runtime_ty(&mut self, ty: &mut RuntimeTy) {
        *ty = ty.map_heads(&mut |head| self.types[head.as_usize()]);
    }
    fn visit_realized_ty(&mut self, ty: &mut RealizedTy) {
        *ty = ty.map_heads(&mut |head| self.types[head.as_usize()]);
    }
    fn visit_template(&mut self, ty: &mut TyTemplate) {
        *ty = ty.map_heads(&mut |head| self.types[head.as_usize()]);
    }
    fn visit_rvalue(&mut self, rvalue: &mut Rvalue) {
        if let Rvalue::PackageConst(slot) = rvalue {
            *slot = self.dep_slots[slot.0 as usize];
        }
        self.super_rvalue(rvalue);
    }
}

/// Pack `bodies` (which currently index `interner`) into a self-contained
/// `InlineMirSection`, returning `(dep_roots, section)` where `dep_roots[0] == root`.
fn pack_inline_mir_section(
    root: SourceRoot,
    interner: &mut ModuleInterner<'_>,
    mut bodies: Vec<MirFunction>,
) -> (Vec<SourceRoot>, InlineMirSection) {
    // Pre-build FuncKey for every FuncId currently in `interner` so the packer
    // doesn't need mutable access to `interner` while visiting.
    let local_func_count = interner.local_func_specs.len();
    let mut all_func_keys: Vec<FuncKey> = Vec::with_capacity(interner.func_targets.len());
    for idx in 0..local_func_count {
        let key = match interner.local_func_specs[idx] {
            LocalFuncSpec::Declared(loc) => interner.source_func_key(loc),
            LocalFuncSpec::GlobalInit { global_id, .. } => FuncKey::GlobalInit(global_id),
            LocalFuncSpec::PackageInit => FuncKey::PackageInit,
            LocalFuncSpec::TagThunk {
                owner,
                member,
                index,
                ..
            } => FuncKey::TagThunk {
                owner,
                member,
                index,
            },
        };
        all_func_keys.push(key);
    }
    all_func_keys.extend(interner.func_imports.iter().cloned());

    let mut file_owners: FxHashMap<usize, SourceRoot> = FxHashMap::default();
    for &(fid, slot) in &interner.foreign_file_owners {
        file_owners.insert(fid.as_usize(), interner.deps.root_of(slot));
    }

    let mut dep_map = HashMap::new();
    dep_map.insert(root, DepSlot::SELF);
    let mut packer = InlineMirPacker {
        root,
        interner,
        all_func_keys: &all_func_keys,
        file_owners: &file_owners,
        dep_roots: vec![root],
        dep_map,
        file_map: FxHashMap::default(),
        type_map: FxHashMap::default(),
        global_map: FxHashMap::default(),
        func_map: FxHashMap::default(),
        section: InlineMirSection::default(),
    };
    for body in &mut bodies {
        packer.visit_function(body);
    }
    packer.section.bodies = bodies;
    (packer.dep_roots, packer.section)
}

struct InlineMirPacker<'a, 'db> {
    root: SourceRoot,
    interner: &'a ModuleInterner<'db>,
    all_func_keys: &'a [FuncKey],
    file_owners: &'a FxHashMap<usize, SourceRoot>,
    dep_roots: Vec<SourceRoot>,
    dep_map: HashMap<SourceRoot, DepSlot>,
    file_map: FxHashMap<BcuFileId, BcuFileId>,
    type_map: FxHashMap<TypeDefId, TypeDefId>,
    global_map: FxHashMap<GlobalId, GlobalId>,
    func_map: FxHashMap<FuncId, FuncId>,
    section: InlineMirSection,
}

impl InlineMirPacker<'_, '_> {
    fn pack_root(&mut self, target: SourceRoot) -> DepSlot {
        if let Some(&slot) = self.dep_map.get(&target) {
            return slot;
        }
        let slot = DepSlot(u32::try_from(self.dep_roots.len()).expect("deps fit u32"));
        self.dep_roots.push(target);
        self.dep_map.insert(target, slot);
        slot
    }

    fn pack_dep_slot(&mut self, old: DepSlot) -> DepSlot {
        let target = self.interner.deps.root_of(old);
        self.pack_root(target)
    }

    fn pack_file(&mut self, old: BcuFileId) -> BcuFileId {
        if let Some(&new_id) = self.file_map.get(&old) {
            return new_id;
        }
        let new_id =
            BcuFileId::new(u32::try_from(self.section.files.len()).expect("files fit u32"));
        self.section
            .files
            .push(self.interner.files[old.as_usize()].clone());
        self.section
            .file_line_starts
            .push(self.interner.file_line_starts[old.as_usize()].clone());
        if let Some(&owner) = self.file_owners.get(&old.as_usize())
            && owner != self.root
        {
            let slot = self.pack_root(owner);
            self.section.foreign_file_owners.push((new_id, slot));
        }
        self.file_map.insert(old, new_id);
        new_id
    }

    fn pack_type(&mut self, old: TypeDefId) -> TypeDefId {
        if let Some(&new_id) = self.type_map.get(&old) {
            return new_id;
        }
        let decl = &self.interner.type_def_decls[old.as_usize()];
        let slot = self.pack_root(decl.root());
        let wire = WireName::qualified(slot, decl.namespace().clone(), decl.name().clone());
        let new_id =
            TypeDefId::new(u32::try_from(self.section.type_defs.len()).expect("type_defs fit u32"));
        self.section.type_defs.push(TypeDefRef::new(wire));
        self.type_map.insert(old, new_id);
        new_id
    }

    fn pack_global(&mut self, old: GlobalId) -> GlobalId {
        if let Some(&new_id) = self.global_map.get(&old) {
            return new_id;
        }
        let decl = &self.interner.global_decls[old.as_usize()];
        let slot = self.pack_root(decl.root());
        let wire = WireName::qualified(slot, decl.namespace().clone(), decl.name().clone());
        let new_id =
            GlobalId::new(u32::try_from(self.section.globals.len()).expect("globals fit u32"));
        self.section.globals.push(GlobalRef::new(wire));
        self.global_map.insert(old, new_id);
        new_id
    }

    fn pack_func(&mut self, old: FuncId) -> FuncId {
        if let Some(&new_id) = self.func_map.get(&old) {
            return new_id;
        }
        let mut key = self.all_func_keys[old.as_usize()].clone();
        self.visit_func_key(&mut key);
        let new_id = FuncId::new(u32::try_from(self.section.funcs.len()).expect("funcs fit u32"));
        self.section.funcs.push(key);
        self.func_map.insert(old, new_id);
        new_id
    }
}

impl MirVisitorMut for InlineMirPacker<'_, '_> {
    fn visit_file(&mut self, id: &mut BcuFileId) {
        *id = self.pack_file(*id);
    }
    fn visit_type_def(&mut self, id: &mut TypeDefId) {
        *id = self.pack_type(*id);
    }
    fn visit_global(&mut self, id: &mut GlobalId, _use: GlobalUse) {
        *id = self.pack_global(*id);
    }
    fn visit_func(&mut self, id: &mut FuncId, _use: FuncUse) {
        *id = self.pack_func(*id);
    }
    fn visit_runtime_ty(&mut self, ty: &mut RuntimeTy) {
        *ty = ty.map_heads(&mut |head| self.pack_type(*head));
    }
    fn visit_realized_ty(&mut self, ty: &mut RealizedTy) {
        *ty = ty.map_heads(&mut |head| self.pack_type(*head));
    }
    fn visit_template(&mut self, ty: &mut TyTemplate) {
        *ty = ty.map_heads(&mut |head| self.pack_type(*head));
    }
    fn visit_rvalue(&mut self, rvalue: &mut Rvalue) {
        if let Rvalue::PackageConst(slot) = rvalue {
            *slot = self.pack_dep_slot(*slot);
        }
        self.super_rvalue(rvalue);
    }
    fn visit_func_key(&mut self, key: &mut FuncKey) {
        match key {
            FuncKey::Free(wn) => *wn = wn.map_key(|s| self.pack_dep_slot(*s)),
            FuncKey::ImplMethod { slot, .. } => *slot = self.pack_dep_slot(*slot),
            _ => {}
        }
        self.super_func_key(key);
    }
}

/// Drop call-site-sensitive `inline` functions (`uses_call_site == true`) from
/// `local_funcs` and `interner.func_imports`, renumbering every remaining
/// `FuncId` across all module tables.
fn compact_slotless_inline_funcs<'db>(
    db: &'db dyn crate::Db,
    interner: &mut ModuleInterner<'db>,
    local_inlines: &FxHashMap<FuncId, LocalInlineEntry>,
    local_funcs: &mut Vec<LocalFunc>,
    local_type_defs: &mut [LocalTypeDef],
    impl_rules: &mut [ImplRule],
) {
    let old_local_count = local_funcs.len();
    let old_total_count = old_local_count + interner.func_imports.len();

    let mut drop_local: Vec<bool> = vec![false; old_local_count];
    for (idx, drop) in drop_local.iter_mut().enumerate() {
        let fid = FuncId::new(u32::try_from(idx).expect("funcs fit u32"));
        if local_inlines
            .get(&fid)
            .is_some_and(|entry| entry.uses_call_site)
        {
            *drop = true;
        }
    }

    let mut drop_import: Vec<bool> = vec![false; interner.func_imports.len()];
    for (imp_idx, drop) in drop_import.iter_mut().enumerate() {
        let fid = FuncId::new(u32::try_from(old_local_count + imp_idx).expect("funcs fit u32"));
        if let Some(ResolvedFunc::Function(func_ref)) = interner.resolve_func(fid)
            && function_uses_call_site(db, func_ref)
        {
            *drop = true;
        }
    }

    if !drop_local.iter().any(|&d| d) && !drop_import.iter().any(|&d| d) {
        return;
    }

    let mut old_to_new: Vec<Option<FuncId>> = vec![None; old_total_count];
    let mut new_local_funcs: Vec<LocalFunc> = Vec::with_capacity(old_local_count);
    for (old_idx, lf) in std::mem::take(local_funcs).into_iter().enumerate() {
        if !drop_local[old_idx] {
            let new_id = FuncId::new(u32::try_from(new_local_funcs.len()).expect("funcs fit u32"));
            old_to_new[old_idx] = Some(new_id);
            new_local_funcs.push(lf);
        }
    }
    let new_local_count = new_local_funcs.len();
    *local_funcs = new_local_funcs;

    let mut new_func_imports: Vec<FuncKey> = Vec::with_capacity(interner.func_imports.len());
    for (imp_idx, key) in std::mem::take(&mut interner.func_imports)
        .into_iter()
        .enumerate()
    {
        if !drop_import[imp_idx] {
            let new_id = FuncId::new(
                u32::try_from(new_local_count + new_func_imports.len()).expect("funcs fit u32"),
            );
            old_to_new[old_local_count + imp_idx] = Some(new_id);
            new_func_imports.push(key);
        }
    }
    interner.func_imports = new_func_imports;

    let mut remap = CompactRemap(&old_to_new);
    for td in local_type_defs {
        remap.visit_local_type_def(td);
    }
    for lf in local_funcs.iter_mut() {
        remap.visit_local_func(lf);
    }
    for rule in impl_rules {
        remap.visit_impl_rule(rule);
    }
    for (fid, _) in &mut interner.global_init_order {
        remap.visit_func(fid, FuncUse::GlobalInitializer);
    }
    if let Some(init) = &mut interner.init_func {
        remap.visit_func(init, FuncUse::Constant);
    }
}

struct CompactRemap<'a>(&'a [Option<FuncId>]);

impl MirVisitorMut for CompactRemap<'_> {
    fn visit_func(&mut self, id: &mut FuncId, _use: FuncUse) {
        *id = self.0[id.as_usize()].unwrap_or_else(|| {
            panic!(
                "dangling reference to call-site-sensitive inline FuncId({}) after Step-1 expansion",
                id.raw()
            )
        });
    }
}
