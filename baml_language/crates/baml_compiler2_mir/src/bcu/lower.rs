//! Package-level Salsa queries (`lower_package`, `lower_package_local`) and
//! $O(1)$ `FuncId` index queries.

use std::sync::Arc;

use baml_base::{SourceFile, SourceRoot};
use baml_bcu::{
    BcuModule, BcuSpan, COMPILER_VERSION, FuncId, FuncKey, GlobalId, LocalFunc, LocalGlobal,
    LocalTypeDecl, LocalTypeDef, SymbolTable, mir as bcu_mir,
};
use baml_compiler2_hir::{
    contributions::Definition,
    item_data::{file_impls, function_data, function_llm_meta, let_source_map},
    loc::{DeclRef, FunctionLoc, LetLoc},
    package::{lang_roots, package_functions},
};
use baml_compiler2_hir_ty::package_interface::interface_digest;
use rustc_hash::{FxBuildHasher, FxHashMap};

use super::{
    BcuResolver, ModuleInterner, bcu_function_origin,
    intern::{LocalFuncSpec, LocalTypeSpec},
    is_builtin_file,
};
use crate::{
    MirInternalError, OptLevel, RuntimeLowering, global_runtime_type, is_model_invoke,
    native_key_for,
};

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
                root.path(db),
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
    let module = inline_package(db, root, local_module, opt);
    if cfg!(debug_assertions) {
        module.validate(false).unwrap_or_else(|e| {
            panic!(
                "lower_package({:?}, {:?}) produced invalid BcuModule: {e}",
                root.path(db),
                opt
            )
        });
    }
    Ok(module)
}

#[salsa::tracked(returns(ref))]
fn package_func_id_map(db: &dyn crate::Db, root: SourceRoot) -> FxHashMap<FunctionLoc<'_>, u32> {
    let funcs = package_functions(db, root);
    let mut map = FxHashMap::with_capacity_and_hasher(funcs.len(), FxBuildHasher);
    for (idx, &func) in funcs.iter().enumerate() {
        map.insert(func, u32::try_from(idx).expect("funcs fit u32"));
    }
    map
}

#[salsa::tracked(returns(ref))]
fn package_global_init_id_map(db: &dyn crate::Db, root: SourceRoot) -> FxHashMap<LetLoc<'_>, u32> {
    let base = package_functions(db, root).len();
    let init_plan = baml_compiler2_hir_ty::globals::package_global_init_plan(db, root);
    let mut map = FxHashMap::with_capacity_and_hasher(init_plan.order.len(), FxBuildHasher);
    for (idx, &binding) in init_plan.order.iter().enumerate() {
        map.insert(binding, u32::try_from(base + idx).expect("funcs fit u32"));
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

/// Look up the [`FuncId`] assigned to a local global initializer `binding`
/// inside `lower_package(db, root, _)`.
pub fn func_id_for_global_init<'db>(
    db: &'db dyn crate::Db,
    root: SourceRoot,
    binding: LetLoc<'db>,
) -> Option<FuncId> {
    package_global_init_id_map(db, root)
        .get(&binding)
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
    let mut interner = ModuleInterner::new(db, root);
    let lowering = RuntimeLowering::of(db, root);
    let root_files: Vec<SourceFile> = root.files(db).clone();

    // 1. Populate local nominal type definitions in reserved order.
    let local_type_count = interner.local_type_specs.len();
    let mut local_type_defs = Vec::with_capacity(local_type_count);
    for idx in 0..local_type_count {
        let (head, decl) = match &interner.local_type_specs[idx] {
            LocalTypeSpec::Class(class_loc, head) => {
                let class_loc = *class_loc;
                let head = head.clone();
                let class_decl = interner.build_local_class_decl(class_loc, &lowering);
                (head, LocalTypeDecl::Class(class_decl))
            }
            LocalTypeSpec::Enum(enum_loc, head) => {
                let enum_loc = *enum_loc;
                let head = head.clone();
                let enum_decl = interner.build_local_enum_decl(enum_loc);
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

    // 3. Lower every local function directly into `baml_bcu::mir::MirFunction`.
    let local_func_count = interner.local_func_specs.len();
    let mut local_funcs = Vec::with_capacity(local_func_count);
    let is_stdlib_root = lang_roots(db).package_of(root).is_some();

    for idx in 0..local_func_count {
        enum Step<'db> {
            Declared(FunctionLoc<'db>),
            GlobalInit(LetLoc<'db>, GlobalId),
            PackageInit,
        }
        let step = match interner.local_func_specs[idx] {
            LocalFuncSpec::Declared(loc) => Step::Declared(loc),
            LocalFuncSpec::GlobalInit { binding, global_id } => {
                Step::GlobalInit(binding, global_id)
            }
            LocalFuncSpec::PackageInit => Step::PackageInit,
        };
        let func_id = FuncId::new(u32::try_from(idx).expect("funcs fit u32"));

        let local_func = match step {
            Step::Declared(func_loc) => {
                let mut mir =
                    crate::lower::lower_function_direct(db, &mut interner, func_id, func_loc, opt)?;
                let key = interner.source_func_key(func_loc);
                let src_file = func_loc.file(db);
                let bcu_file = interner.intern_file(src_file);
                let func_data = function_data(db, func_loc);
                mir.signature = Some(crate::signature::build_runtime_signature(
                    db,
                    func_loc,
                    &mut interner,
                ));
                mir.origin =
                    bcu_function_origin(is_builtin_file(db, src_file), func_data.metadata.origin);
                mir.body_meta = if function_llm_meta(db, func_loc).is_some() {
                    Some(bcu_mir::FunctionMeta::Llm)
                } else if is_model_invoke(db, func_loc) {
                    Some(bcu_mir::FunctionMeta::ModelInvoke)
                } else {
                    None
                };
                mir.trace_passthrough = func_data.metadata.trace_passthrough;
                if let bcu_mir::MirFunctionKind::Builtin { native_key, .. } = &mut mir.kind {
                    *native_key = is_stdlib_root.then(|| native_key_for(db, func_loc));
                }
                mir.loop_form = crate::optimize::inline::loop_form(db, func_loc)
                    .map(|lf| interner.intern_func(DeclRef::Source(lf)));
                LocalFunc {
                    key,
                    file: Some(bcu_file),
                    body: mir,
                }
            }
            Step::GlobalInit(binding, global_id) => {
                let mir = crate::lower::lower_global_initializer_direct(
                    db,
                    &mut interner,
                    func_id,
                    binding,
                    opt,
                )?;
                let bcu_file = interner.intern_file(binding.file(db));
                LocalFunc {
                    key: FuncKey::GlobalInit(global_id),
                    file: Some(bcu_file),
                    body: mir,
                }
            }
            Step::PackageInit => {
                let mir =
                    crate::lower::lower_package_init_direct(db, &mut interner, func_id, root)?;
                LocalFunc {
                    key: FuncKey::PackageInit,
                    file: None,
                    body: mir,
                }
            }
        };
        local_funcs.push(local_func);
    }

    // 4. Package-local `implements` rules.
    let mut impl_rules = Vec::new();
    for &file in &root_files {
        for &block in file_impls(db, file) {
            if let Some(rule) = crate::impl_rules::build_impl_rule(db, block, &mut interner) {
                impl_rules.push(rule);
            }
        }
    }

    let meta_digest = interface_digest(db, root);
    let dependencies = interner.deps.locators(db, |r| interface_digest(db, r));

    Ok(BcuModule {
        meta_digest,
        compiler_version: COMPILER_VERSION.to_owned(),
        dependencies,
        files: interner.files,
        type_defs: SymbolTable::from_parts(local_type_defs, interner.type_imports),
        globals: SymbolTable::from_parts(local_globals, interner.global_imports),
        funcs: SymbolTable::from_parts(local_funcs, interner.func_imports),
        impl_rules,
        global_init_order: interner.global_init_order,
        init_func: interner.init_func,
        test_init: None,
    })
}

/// Run O2 inlining and post-inlining cleanup over every declared function in
/// `local_module`, appending any newly-referenced foreign symbols as imports.
fn inline_package<'db>(
    db: &'db dyn crate::Db,
    root: SourceRoot,
    local_module: &Arc<BcuModule>,
    opt: OptLevel,
) -> Arc<BcuModule> {
    let mut interner = ModuleInterner::from_module(db, root, local_module)
        .unwrap_or_else(|e| unreachable!("a freshly lowered local BcuModule always resolves: {e}"));
    let mut foreign_resolvers: FxHashMap<SourceRoot, (&'db BcuModule, BcuResolver<'db, 'db>)> =
        FxHashMap::default();
    let mut local_funcs = local_module.funcs.locals().to_vec();
    let mut any_changed = false;

    for (idx, &func_loc) in package_functions(db, root).iter().enumerate() {
        let func_id = FuncId::new(u32::try_from(idx).expect("funcs fit u32"));
        let callee = bcu_mir::InlineCallee::Func(func_id);
        let func = &mut local_funcs[idx].body;
        if crate::optimize::inline::inline_function(
            &mut interner,
            local_module,
            &mut foreign_resolvers,
            func_loc,
            &callee,
            func,
            opt,
        ) {
            any_changed = true;
            crate::optimize::optimize_function_tree(&mut interner, &callee, func, opt);
            if crate::optimize::inline::release_cells(func) {
                crate::optimize::optimize_function_tree(&mut interner, &callee, func, opt);
            }
        }
    }

    if !any_changed {
        return Arc::clone(local_module);
    }

    let dependencies = interner.deps.locators(db, |r| interface_digest(db, r));
    Arc::new(BcuModule {
        meta_digest: local_module.meta_digest,
        compiler_version: local_module.compiler_version.clone(),
        dependencies,
        files: interner.files,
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
    })
}
