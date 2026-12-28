//! The code pass: every body of a package compiled into its code bucket
//! against the package's resolver — serially, or across workers with each
//! item's tables remapped into the unit's at the merge.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use baml_base::SourceFile;
use baml_compiler2_hir::loc::{DeclRef, FunctionLoc};
use baml_compiler2_mir::{
    BcuLookup, BcuModule, BcuResolver, FuncId, InlineCallee, MirFunction, MirFunctionBody,
    MirFunctionKind, ResolvedFunc, native_key_for,
};
use baml_linker_types::{DeclKey, DepSlot, import_operand, import_ordinal};
use bex_vm_types::{
    Function, GlobalIndex, Object, ObjectIndex, ObjectPool, TypeHead,
    head_walk::{visit_function_heads_mut, visit_object_heads_mut},
    relink::{IndexOperand, visit_index_operands, visit_object_operands},
};

use super::TypePass;
use crate::{
    ClassFieldSnapshot, GenericFunctionInterner, MirCodegenContext, OptLevel,
    attach_function_metadata, build_line_starts, builtin_emit_function, compile_lambdas,
    emit::compile_mir_function,
    refs::{ImportTables, LocalTables, Own, PackageRefs},
};

/// One package after its code pass: every body compiled into the code
/// bucket, and the resolver that grew while compiling them.
pub(super) struct BodyPass<'db> {
    pub(super) code: ObjectPool,
    /// The code-bucket offset of every compiled function.
    pub(super) offsets: HashMap<FunctionLoc<'db>, u32>,
    /// The code-bucket offset of every compiled `FuncKey::TagThunk`.
    pub(super) tag_thunk_offsets: HashMap<FuncId, u32>,
    pub(super) refs: RefTables,
}

/// The interned tables a resolver accumulated, detached from its borrows.
pub(super) struct RefTables {
    pub(super) deps: baml_compiler2_hir::package::DependencyTable,
    pub(super) imports: ImportTables,
}

impl RefTables {
    pub(super) fn of(refs: PackageRefs<'_, '_>) -> Self {
        Self {
            deps: refs.deps,
            imports: refs.imports,
        }
    }

    pub(super) fn attach<'w, 'db>(
        self,
        db: &'db dyn crate::Db,
        root: baml_base::SourceRoot,
        own: Own<'w, 'db>,
    ) -> PackageRefs<'w, 'db> {
        PackageRefs::with_tables(db, root, own, self.deps, self.imports)
    }
}

/// Compile one bytecode body — its lambda children first — into `objects`
/// based at `objects_base`, resolving every reference through `refs`.
#[expect(clippy::too_many_arguments)]
fn compile_body<'db>(
    lookup: &dyn BcuLookup<'db>,
    refs: &mut PackageRefs<'_, 'db>,
    class_fields: &ClassFieldSnapshot<'db>,
    objects: &mut ObjectPool,
    objects_base: usize,
    callee: &InlineCallee,
    mir: &MirFunction,
    body: &MirFunctionBody,
    line_starts: &[u32],
    source_file: &str,
    opt: OptLevel,
) -> Function {
    let empty_spawn_capture_indices = HashSet::new();
    let lambda_info = compile_lambdas(
        lookup,
        callee,
        &mir.lambdas,
        Some(body),
        &empty_spawn_capture_indices,
        line_starts,
        source_file,
        &mut *refs,
        class_fields,
        objects,
        objects_base,
        opt,
    );
    let lambda_object_indices: Vec<usize> = lambda_info.iter().map(|(idx, _)| *idx).collect();
    let lambda_names: Vec<String> = lambda_info.iter().map(|(_, name)| name.clone()).collect();
    let type_param_names: &[String] = mir
        .signature
        .as_ref()
        .map_or(&[], |sig| sig.type_param_names.as_slice());
    let ctx = MirCodegenContext {
        lookup,
        refs,
        class_fields,
        objects,
        objects_base,
        lambda_object_indices: &lambda_object_indices,
        lambda_names: &lambda_names,
        spawn_capture_indices: &empty_spawn_capture_indices,
        type_param_names,
    };
    let mut function = compile_mir_function(
        body,
        &mir.inline_scopes,
        mir.arity,
        crate::refs::function_identity(lookup, callee),
        mir.span,
        line_starts,
        ctx,
        opt,
    );
    function.source_file = source_file.to_string();
    function
}

/// Per-file display metadata cached once per package emit.
fn file_metadata(
    db: &dyn crate::Db,
    files: &[SourceFile],
) -> HashMap<SourceFile, (String, Arc<[u32]>)> {
    files
        .iter()
        .map(|&file| {
            let source_file = baml_compiler2_hir::file_package::artifact_source_path(db, file);
            let line_starts: Arc<[u32]> = build_line_starts(file.text(db)).into();
            (file, (source_file, line_starts))
        })
        .collect()
}

/// `refs` continues the type pass's resolver: the imports its declarations
/// interned come first in the unit's tables, then everything the bodies add.
pub(super) fn emit_bodies<'db>(
    db: &'db dyn crate::Db,
    resolver: &dyn BcuLookup<'db>,
    module: &BcuModule,
    class_fields: &ClassFieldSnapshot<'db>,
    types: &TypePass<'db>,
    refs: RefTables,
    opt: OptLevel,
) -> BodyPass<'db> {
    let pass = if types.slotted.len() > 1
        && rayon::current_num_threads() > 1
        && rayon::current_thread_index().is_none()
        && db.parallel_db_handle().is_some()
    {
        emit_bodies_parallel(db, resolver, module, class_fields, types, refs, opt)
    } else {
        emit_bodies_serial(db, resolver, module, class_fields, types, refs, opt)
    };
    emit_tag_thunks(db, resolver, module, class_fields, types, pass, opt)
}

/// Compile every local `FuncKey::TagThunk` into the code bucket after all
/// slotted functions (shared by both serial and parallel paths so emitted bytes
/// remain identical).
fn emit_tag_thunks<'db>(
    db: &'db dyn crate::Db,
    resolver: &dyn BcuLookup<'db>,
    module: &BcuModule,
    class_fields: &ClassFieldSnapshot<'db>,
    types: &TypePass<'db>,
    mut pass: BodyPass<'db>,
    opt: OptLevel,
) -> BodyPass<'db> {
    let base = types.tables.code_base() as usize;
    let is_stdlib = types.root.kind(db) == baml_base::SourceRootKind::Stdlib;
    let mut refs = pass.refs.attach(db, types.root, Own::Unit(&types.tables));
    for (idx, local_func) in module.funcs.locals().iter().enumerate() {
        if !matches!(local_func.key, baml_bcu::FuncKey::TagThunk { .. }) {
            continue;
        }
        let func_id = FuncId::new(u32::try_from(idx).expect("funcs fit u32"));
        let callee = InlineCallee::Func(func_id);
        let mir = &local_func.body;
        let MirFunctionKind::Bytecode(body) = &mir.kind else {
            continue;
        };
        let mut compiled = compile_body(
            resolver,
            &mut refs,
            class_fields,
            &mut pass.code,
            base,
            &callee,
            mir,
            body,
            &[],
            "",
            opt,
        );
        attach_function_metadata(resolver, mir, is_stdlib, &mut refs, &mut compiled);
        let offset = u32::try_from(pass.code.len()).expect("code bucket fits u32");
        pass.code.push(Object::Function(Box::new(compiled)));
        pass.tag_thunk_offsets.insert(func_id, offset);
    }
    pass.refs = RefTables::of(refs);
    pass
}

/// The code pass, serial: the reference implementation.
fn emit_bodies_serial<'db>(
    db: &'db dyn crate::Db,
    resolver: &dyn BcuLookup<'db>,
    module: &BcuModule,
    class_fields: &ClassFieldSnapshot<'db>,
    types: &TypePass<'db>,
    refs: RefTables,
    opt: OptLevel,
) -> BodyPass<'db> {
    let file_meta = file_metadata(db, &types.files);
    let base = types.tables.code_base() as usize;
    let mut refs = refs.attach(db, types.root, Own::Unit(&types.tables));
    let mut code = ObjectPool::default();
    let mut offsets = HashMap::new();
    let local_funcs = module.funcs.locals();
    debug_assert!(
        local_funcs.len() >= types.slotted.len(),
        "BcuModule local functions must cover every slotted function"
    );

    let is_stdlib = types.root.kind(db) == baml_base::SourceRootKind::Stdlib;
    for (idx, &(function, _)) in types.slotted.iter().enumerate() {
        let func_id = FuncId::new(u32::try_from(idx).expect("funcs fit u32"));
        debug_assert_eq!(
            resolver.resolve_func(func_id),
            Some(ResolvedFunc::Function(DeclRef::Source(function))),
            "BcuModule local func slot {idx} matches package_functions order"
        );
        let callee = InlineCallee::Func(func_id);
        let mir = &local_funcs[idx].body;
        let (source_file, line_starts) = &file_meta[&function.file(db)];
        let mut compiled = match &mir.kind {
            MirFunctionKind::Bytecode(body) => compile_body(
                resolver,
                &mut refs,
                class_fields,
                &mut code,
                base,
                &callee,
                mir,
                body,
                line_starts,
                source_file,
                opt,
            ),
            MirFunctionKind::Builtin {
                kind,
                native_key__vm_only: native_key,
                ..
            } => {
                let native_path = native_key
                    .as_deref()
                    .map(Cow::Borrowed)
                    .unwrap_or_else(|| Cow::Owned(native_key_for(db, function)));
                match builtin_emit_function(
                    *kind,
                    crate::refs::function_identity(resolver, &callee),
                    &native_path,
                    mir.arity,
                ) {
                    Some(function) => function,
                    // Intrinsics and `__await_any` have no callable body.
                    None => continue,
                }
            }
        };
        attach_function_metadata(resolver, mir, is_stdlib, &mut refs, &mut compiled);
        place_function(&types.tables, &mut code, &mut offsets, function, compiled);
    }
    BodyPass {
        code,
        offsets,
        tag_thunk_offsets: HashMap::new(),
        refs: RefTables::of(refs),
    }
}

/// Pool a compiled function at the next code offset, recording the offset
/// by declaration: the export tables carry it, so lambdas and literals may
/// interleave with the slot-owning functions in the code bucket.
fn place_function<'db>(
    tables: &LocalTables<'db>,
    code: &mut ObjectPool,
    offsets: &mut HashMap<FunctionLoc<'db>, u32>,
    function: FunctionLoc<'db>,
    compiled: Function,
) {
    let offset = u32::try_from(code.len()).expect("code bucket fits u32");
    code.push(Object::Function(Box::new(compiled)));
    debug_assert_eq!(
        tables.function_slots.get(&function).copied(),
        Some(u32::try_from(offsets.len()).expect("slots fit u32")),
        "the code pass visits slot-owning functions in slot order"
    );
    offsets.insert(function, offset);
}

/// One worker's output for one body: the compiled function, the fragment
/// pool it minted into, and the import tables it interned — item-local
/// ordinals, remapped into the unit's tables at the merge.
struct WorkerItem {
    function: Function,
    fragment: ObjectPool,
    refs: RefTables,
}

/// Per-body display metadata passed to parallel workers.
struct BodySeed {
    func_id: FuncId,
    source_file: String,
    line_starts: Arc<[u32]>,
}

/// The code pass, parallel: byte-identical to the serial pass.
///
/// After `lower_package` has built the package's [`BcuModule`], each worker
/// thread takes one cloned database handle and one warm [`BcuResolver`] for
/// its lifetime, pulls body indices dynamically, and compiles each body into a
/// fresh fragment pool based at the code bucket's start with a fresh resolver
/// whose dependency slots and import ordinals are numbered by first use WITHIN
/// THE ITEM. The serial merge then splices the fragments in the serial pass's
/// order, replaying each item's dependency table and remapping its ordinals
/// into the unit-wide tables — first use per item, items in order, is exactly
/// the order the serial pass interns in — and replaying the generic-value
/// interning the serial pass performs across bodies.
fn emit_bodies_parallel<'db>(
    db: &'db dyn crate::Db,
    main_resolver: &dyn BcuLookup<'db>,
    module: &BcuModule,
    class_fields: &ClassFieldSnapshot<'db>,
    types: &TypePass<'db>,
    refs: RefTables,
    opt: OptLevel,
) -> BodyPass<'db> {
    let file_meta = file_metadata(db, &types.files);
    let local_funcs = module.funcs.locals();
    debug_assert!(
        local_funcs.len() >= types.slotted.len(),
        "BcuModule local functions must cover every slotted function"
    );

    let seeds: Vec<BodySeed> = types
        .slotted
        .iter()
        .enumerate()
        .map(|(idx, &(function, _))| {
            let (source_file, line_starts) = &file_meta[&function.file(db)];
            BodySeed {
                func_id: FuncId::new(u32::try_from(idx).expect("funcs fit u32")),
                source_file: source_file.clone(),
                line_starts: Arc::clone(line_starts),
            }
        })
        .collect();

    let base = types.tables.code_base() as usize;
    let root = types.root;
    let tables = &types.tables;
    if opt >= OptLevel::One {
        // Pre-warm escape-summary SCC tables (and any stdlib MIR they read) on
        // the calling thread before entering `rayon::scope`, so parallel emit
        // workers do not contend on cold package lowering.
        let _ = baml_compiler2_mir::escape::recursive_functions(db, root, opt);
        for &pkg in baml_compiler2_hir::package::visible_packages(db, root) {
            if pkg.kind(db) == baml_base::SourceRootKind::Stdlib {
                let _ = baml_compiler2_mir::escape::recursive_functions(db, pkg, opt);
            }
        }
    }
    let num_workers = rayon::current_num_threads().min(seeds.len()).max(1);

    // Clone one database handle per worker on the calling thread (`db` is !Sync).
    let handles: Vec<Box<dyn crate::Db + Send>> = (0..num_workers)
        .map(|_| {
            db.parallel_db_handle().unwrap_or_else(|| {
                unreachable!("parallel emit runs only where the database hands out handles")
            })
        })
        .collect();

    let mut worker_outputs: Vec<Vec<(usize, Option<WorkerItem>)>> =
        (0..num_workers).map(|_| Vec::new()).collect();
    let next_idx = AtomicUsize::new(0);

    rayon::scope(|s| {
        for (handle, out) in handles.into_iter().zip(worker_outputs.iter_mut()) {
            let next_idx = &next_idx;
            let seeds = &seeds;
            s.spawn(move |_| {
                let worker_db: &dyn crate::Db = &*handle;
                salsa::attach_allow_change(worker_db, || {
                    let resolver =
                        BcuResolver::new(worker_db, root, module).unwrap_or_else(|err| {
                            unreachable!("main thread already bound BcuResolver: {err}")
                        });
                    loop {
                        let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                        if idx >= seeds.len() {
                            break;
                        }
                        let seed = &seeds[idx];
                        let mir = &local_funcs[idx].body;
                        let item = match &mir.kind {
                            MirFunctionKind::Bytecode(body) => {
                                let mut refs = PackageRefs::new(worker_db, root, Own::Unit(tables));
                                let mut fragment = ObjectPool::default();
                                let callee = InlineCallee::Func(seed.func_id);
                                let function = compile_body(
                                    &resolver,
                                    &mut refs,
                                    class_fields,
                                    &mut fragment,
                                    base,
                                    &callee,
                                    mir,
                                    body,
                                    &seed.line_starts,
                                    &seed.source_file,
                                    opt,
                                );
                                Some(WorkerItem {
                                    function,
                                    fragment,
                                    refs: RefTables::of(refs),
                                })
                            }
                            // Builtins mint nothing; the serial merge constructs them.
                            MirFunctionKind::Builtin { .. } => None,
                        };
                        out.push((idx, item));
                    }
                });
            });
        }
    });

    let mut compiled: Vec<Option<WorkerItem>> = (0..seeds.len()).map(|_| None).collect();
    for batch in worker_outputs {
        for (idx, item) in batch {
            compiled[idx] = item;
        }
    }

    let mut refs = refs.attach(db, root, Own::Unit(tables));
    let mut code = ObjectPool::default();
    let mut offsets = HashMap::new();
    let mut intern = GenericFunctionInterner::default();
    let is_stdlib = root.kind(db) == baml_base::SourceRootKind::Stdlib;
    for ((idx, &(function, _)), item) in types.slotted.iter().enumerate().zip(compiled) {
        let func_id = seeds[idx].func_id;
        debug_assert_eq!(
            main_resolver.resolve_func(func_id),
            Some(ResolvedFunc::Function(DeclRef::Source(function))),
            "BcuModule local func slot {idx} matches package_functions order"
        );
        let mir = &local_funcs[idx].body;
        let mut compiled = match item {
            Some(item) => merge_item(&mut code, base, item, &mut refs, &mut intern),
            None => {
                let MirFunctionKind::Builtin {
                    kind,
                    native_key__vm_only: native_key,
                    ..
                } = &mir.kind
                else {
                    unreachable!("parallel workers compile every bytecode function")
                };
                let native_path = native_key
                    .as_deref()
                    .map(Cow::Borrowed)
                    .unwrap_or_else(|| Cow::Owned(native_key_for(db, function)));
                match builtin_emit_function(
                    *kind,
                    crate::refs::function_identity(main_resolver, &InlineCallee::Func(func_id)),
                    &native_path,
                    mir.arity,
                ) {
                    Some(function) => function,
                    None => continue,
                }
            }
        };
        attach_function_metadata(main_resolver, mir, is_stdlib, &mut refs, &mut compiled);
        place_function(tables, &mut code, &mut offsets, function, compiled);
    }
    BodyPass {
        code,
        offsets,
        tag_thunk_offsets: HashMap::new(),
        refs: RefTables::of(refs),
    }
}

/// Splice one worker's fragment into the unit's code bucket, remapping the
/// item's dependency slots and import ordinals into the unit's tables and
/// every fragment-relative object operand to its merged index, with the
/// generic-value interning the serial pass performs replayed in order.
///
/// The item's dependency table is replayed first, in its own slot order. The
/// item met its dependencies in the order the serial pass meets them while
/// compiling the same body, and a slot interns the hops of its path before
/// the slot itself, so replaying that order interns in the unit exactly the
/// packages the serial pass would, in the order it would. The dependency
/// table is shared by both import spaces: remapping the spaces one after the
/// other instead would intern a body's object imports' packages ahead of its
/// global imports' packages.
fn merge_item(
    code: &mut ObjectPool,
    base: usize,
    item: WorkerItem,
    refs: &mut PackageRefs<'_, '_>,
    intern: &mut GenericFunctionInterner,
) -> Function {
    let WorkerItem {
        mut function,
        fragment,
        refs: item_refs,
    } = item;
    let db = refs.db;
    let PackageRefs { deps, imports, .. } = refs;
    // The unit's slot for each of the item's, by the item's slot number.
    let slots: Vec<DepSlot> = std::iter::once(DepSlot::SELF)
        .chain(item_refs.deps.roots().map(|root| deps.slot(db, root)))
        .collect();
    let remap = |space: &crate::refs::ImportSpace, target: &mut crate::refs::ImportSpace| {
        space
            .entries()
            .iter()
            .map(|entry| {
                let key = DeclKey {
                    dep: slots[entry.key.dep.0 as usize],
                    path: entry.key.path.clone(),
                };
                target.intern(key)
            })
            .collect::<Vec<usize>>()
    };
    let object_remap = remap(&item_refs.imports.objects, &mut imports.objects);
    let global_remap = remap(&item_refs.imports.globals, &mut imports.globals);
    let remap_global = |slot: &mut GlobalIndex| {
        if let Some(ordinal) = import_ordinal(slot.raw()) {
            *slot = GlobalIndex::from_raw(import_operand(global_remap[ordinal]));
        }
    };
    // A head is a declaration operand: an import ordinal remaps to the
    // unit's; a local names a type bucket, final before the code pass.
    let mut remap_head = |head: &mut TypeHead| {
        if let Some(ordinal) = import_ordinal(head.operand().raw()) {
            *head = TypeHead::unresolved_operand(ObjectIndex::from_raw(import_operand(
                object_remap[ordinal],
            )));
        }
    };

    // Pass 1: append in mint order, interning generic values by their
    // unit-wide identity — so global operands (a value's base slot may be an
    // import) and heads (its type arguments) are remapped first. Completed
    // before any object rewrite so references to later mints resolve too.
    let mut index_map: Vec<usize> = Vec::with_capacity(fragment.len());
    let mut appended: Vec<usize> = Vec::new();
    for mut object in fragment {
        visit_object_operands(&mut object, |operand| {
            if let IndexOperand::Global(slot) = operand {
                remap_global(slot);
            }
        });
        visit_object_heads_mut(&mut object, &mut remap_head);
        let index = base + code.len();
        if let Object::GenericFunction(generic) = &object
            && let Some(existing) = intern.get_or_insert(generic, index)
        {
            index_map.push(existing);
            continue;
        }
        appended.push(code.len());
        code.push(object);
        index_map.push(index);
    }

    // Pass 2: object operands — an import to its unit ordinal, a
    // fragment-relative mint to its merged index; type objects below the
    // code base are already final.
    let remap_object = |index: &mut ObjectIndex| {
        let raw = index.raw();
        if let Some(ordinal) = import_ordinal(raw) {
            *index = ObjectIndex::from_raw(import_operand(object_remap[ordinal]));
        } else if raw >= base {
            *index = ObjectIndex::from_raw(index_map[raw - base]);
        }
    };
    for &local in &appended {
        visit_object_operands(&mut code[ObjectIndex::from_raw(local)], |operand| {
            if let IndexOperand::Object(index) = operand {
                remap_object(index);
            }
        });
    }
    visit_index_operands(&mut function, |operand| match operand {
        IndexOperand::Object(index) => remap_object(index),
        IndexOperand::Global(slot) => remap_global(slot),
    });
    visit_function_heads_mut(&mut function, &mut remap_head);
    function
}
