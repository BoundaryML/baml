//! Deterministic, local-first symbol interner (`ModuleInterner`) for lowering
//! one package directly into `baml_bcu::BcuModule`.

use baml_base::{FileId, Name, SourceFile, SourceRoot, Span};
use baml_bcu::{
    BcuFileId, BcuModule, BcuSpan, FuncId, FuncKey, GlobalId, Id, LocalClassDecl, LocalClassField,
    LocalEnumDecl, LocalEnumVariant, LocalInterfaceDecl, LocalInterfaceField, LocalInterfaceMethod,
    LocalTagEntry, TypeDefId, TypeDefRef, mir as bcu_mir,
};
use baml_compiler2_hir::{
    contributions::Definition,
    file_package::{artifact_source_path, file_package},
    item_data::{
        MethodOwner, class_data, enum_data, file_classes, file_enums, file_interfaces, file_lets,
        file_tagged_functions, file_type_aliases, function_data, interface_data,
        is_required_interface_method, let_data, method_owner, type_alias_data,
    },
    loc::{ClassLoc, DeclRef, EnumLoc, FunctionLoc, InterfaceLoc, LetLoc, TypeAliasLoc},
    package::{DependencyTable, owns_no_slot, package_functions, visible_packages},
};
use baml_compiler2_hir_ty::{
    callable::ExternalCallTarget,
    extern_loc::{
        ClassRef, EnumRef, ExternFunctionLoc, ExternRowAddr, FunctionRef,
        GlobalRef as HirGlobalRef, InterfaceRef,
    },
    impls::is_compare_interface,
    layout,
    lower::qualify_def,
};
use baml_type::{DeclName, WireName, wire::DepSlot};
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

use super::{
    BcuLookup, BcuResolveError, BcuResolver, DeclBound, DeclImplKey, ResolvedFunc,
    decl_impl_key_for_source_block, decl_impl_key_from_identity,
    remap::remap_func_key_with_delta,
    resolve::{resolve_func_key_with, resolve_global_by_decl},
    runtime_fields,
};
use crate::{MirInternalError, RuntimeLowering, tir2_to_template};

pub(super) enum LocalTypeSpec<'db> {
    Class(ClassLoc<'db>, DeclName),
    Enum(EnumLoc<'db>, DeclName),
    Interface(InterfaceLoc<'db>, DeclName),
    RecursiveAlias(TypeAliasLoc<'db>, DeclName),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TagOwnerDecl<'db> {
    Class(ClassLoc<'db>),
    Enum(EnumLoc<'db>),
}

pub(super) enum LocalFuncSpec<'db> {
    Declared(FunctionLoc<'db>),
    GlobalInit {
        binding: LetLoc<'db>,
        global_id: GlobalId,
    },
    PackageInit,
    TagThunk {
        owner: TypeDefId,
        owner_decl: TagOwnerDecl<'db>,
        member: Option<u32>,
        index: u32,
    },
    FunctionTagThunk {
        function: FunctionLoc<'db>,
        index: u32,
    },
}

/// Snapshot of a [`ModuleInterner`]'s table lengths before lowering or
/// inlining a single function on a parallel worker.
///
/// Every ID strictly below its corresponding checkpoint length is shared
/// 1-to-1 with the main interner and needs no remapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct InternerCheckpoint {
    pub(super) deps: usize,
    pub(super) files: usize,
    pub(super) types: usize,
    pub(super) globals: usize,
    pub(super) funcs: usize,
}

/// One extra file interned by a parallel worker (either backed by a local
/// `SourceFile` or a foreign file pulled from a `.bmeta` `InlineMirSection`).
pub(super) enum ExtraFile {
    Source(SourceFile),
    Foreign {
        owner: SourceRoot,
        rel_path: String,
        line_starts: Vec<u32>,
    },
}

/// `'static + Send` record of the new dependencies, foreign files, and imports
/// interned while a parallel worker lowered or inlined one function, in exact
/// first-encounter order.
#[derive(Default)]
pub(super) struct ImportDelta {
    pub(super) deps: Vec<SourceRoot>,
    pub(super) extra_files: Vec<ExtraFile>,
    pub(super) type_imports: Vec<DeclName>,
    pub(super) global_imports: Vec<DeclName>,
    pub(super) func_imports: Vec<FuncKey>,
}

impl ImportDelta {
    pub(super) fn is_empty(&self) -> bool {
        self.deps.is_empty()
            && self.extra_files.is_empty()
            && self.type_imports.is_empty()
            && self.global_imports.is_empty()
            && self.func_imports.is_empty()
    }
}

/// Per-function lookup table mapping a parallel worker's item-local import IDs
/// (`>= base.*`) into the main [`ModuleInterner`]'s ID space.
pub(super) struct DeltaRemap {
    base: InternerCheckpoint,
    deps: Vec<DepSlot>,
    files: Vec<BcuFileId>,
    types: Vec<TypeDefId>,
    globals: Vec<GlobalId>,
    funcs: Vec<FuncId>,
    is_identity: bool,
    types_identity: bool,
}

impl DeltaRemap {
    pub(super) fn is_identity(&self) -> bool {
        self.is_identity
    }

    pub(super) fn types_are_identity(&self) -> bool {
        self.types_identity
    }

    pub(super) fn dep_slot(&self, slot: DepSlot) -> DepSlot {
        let Some(dep_idx) = slot.dependency_index() else {
            return DepSlot::SELF;
        };
        if dep_idx < self.base.deps {
            slot
        } else {
            self.deps[dep_idx - self.base.deps]
        }
    }

    pub(super) fn file(&self, id: BcuFileId) -> BcuFileId {
        let idx = id.as_usize();
        if idx < self.base.files {
            id
        } else {
            self.files[idx - self.base.files]
        }
    }

    pub(super) fn type_def(&self, id: TypeDefId) -> TypeDefId {
        shifted(self.base.types, &self.types, id)
    }

    pub(super) fn global(&self, id: GlobalId) -> GlobalId {
        shifted(self.base.globals, &self.globals, id)
    }

    pub(super) fn func(&self, id: FuncId) -> FuncId {
        shifted(self.base.funcs, &self.funcs, id)
    }
}

/// `id` itself below `base`, else the main interner's id `table` records for it.
fn shifted<K>(base: usize, table: &[Id<K>], id: Id<K>) -> Id<K> {
    id.as_usize()
        .checked_sub(base)
        .map_or(id, |offset| table[offset])
}

/// Intern each of a worker's `items` (the ones it assigned ids `expected(0..)`
/// to) into the main interner, in order; also whether every id came out as
/// the worker's.
fn replay<T, I: PartialEq>(
    items: Vec<T>,
    expected: impl Fn(usize) -> I,
    mut intern: impl FnMut(T) -> I,
) -> (Vec<I>, bool) {
    let mut same = true;
    let mapped = items
        .into_iter()
        .enumerate()
        .map(|(offset, item)| {
            let expected = expected(offset);
            let mapped = intern(item);
            same &= mapped == expected;
            mapped
        })
        .collect();
    (mapped, same)
}

/// Deterministic, local-first symbol interner for lowering one package into a
/// [`BcuModule`].
///
/// Construction (`ModuleInterner::new`) pre-assigns every local `TypeDefId`,
/// `GlobalId`, `FuncId`, and `BcuFileId` before any import is interned,
/// upholding `SymbolTable`'s local-first layout invariant by construction.
pub struct ModuleInterner<'db> {
    pub(super) db: &'db dyn crate::Db,
    pub(super) root: SourceRoot,
    pub(super) deps: DependencyTable,

    // Source files (package files first, plus any foreign files reached by O2
    // cross-package inlining spans).
    pub(super) files: Vec<String>,
    pub(super) file_line_starts: Vec<Vec<u32>>,
    pub(super) foreign_file_owners: Vec<(BcuFileId, DepSlot)>,
    pub(super) file_sources: Vec<Option<SourceFile>>,
    file_by_id: FxHashMap<FileId, BcuFileId>,
    file_by_root_path: FxHashMap<(SourceRoot, String), BcuFileId>,
    known_files: FxHashMap<FileId, SourceFile>,

    // TypeDefs: locals occupy `0..local_type_specs.len()`, imports follow.
    pub(super) local_type_specs: Vec<LocalTypeSpec<'db>>,
    pub(super) type_def_decls: Vec<DeclName>,
    local_type_by_head: FxHashMap<DeclName, TypeDefId>,
    type_import_by_head: FxHashMap<DeclName, TypeDefId>,
    pub(super) type_imports: Vec<TypeDefRef>,

    // Globals: locals occupy `0..local_lets.len()`, imports follow.
    pub(super) local_lets: Vec<(LetLoc<'db>, DeclName)>,
    pub(super) global_decls: Vec<DeclName>,
    global_refs: Vec<HirGlobalRef<'db>>,
    local_global_by_let: FxHashMap<LetLoc<'db>, GlobalId>,
    local_global_by_head: FxHashMap<DeclName, GlobalId>,
    global_import_by_head: FxHashMap<DeclName, GlobalId>,
    pub(super) global_imports: Vec<baml_bcu::GlobalRef>,

    // Funcs: locals occupy `0..local_func_specs.len()`, imports follow.
    pub(super) local_func_specs: Vec<LocalFuncSpec<'db>>,
    pub(super) func_targets: Vec<ResolvedFunc<'db>>,
    pub(super) local_func_by_loc: FxHashMap<FunctionLoc<'db>, FuncId>,
    local_init_by_let: FxHashMap<LetLoc<'db>, FuncId>,
    pub(super) global_init_order: Vec<(FuncId, GlobalId)>,
    pub(super) init_func: Option<FuncId>,
    local_tag_thunk_ids: FxHashMap<(TypeDefId, Option<u32>, u32), FuncId>,
    local_function_tag_thunk_ids: FxHashMap<(FunctionLoc<'db>, u32), FuncId>,
    func_import_by_ref: FxHashMap<FunctionRef<'db>, FuncId>,
    func_import_by_key: FxHashMap<FuncKey, FuncId>,
    pub(super) func_imports: Vec<FuncKey>,
}

impl<'db> ModuleInterner<'db> {
    /// Pre-register all local files, nominal type definitions, globals, and
    /// callables of `root` in deterministic order (including temporary slots
    /// for call-site-sensitive `inline` functions before Step-1 compaction).
    pub fn new(db: &'db dyn crate::Db, root: SourceRoot) -> Self {
        Self::new_with_slotless(db, root, true)
    }

    fn new_with_slotless(
        db: &'db dyn crate::Db,
        root: SourceRoot,
        include_slotless_inline: bool,
    ) -> Self {
        let root_files: Vec<SourceFile> = root.files(db).clone();
        let lowering = RuntimeLowering::of(db, root);

        // 1. Files: own package's files first; also index visible packages'
        //    files so O2 cross-package inlining spans can be interned cleanly.
        let mut files = Vec::with_capacity(root_files.len());
        let mut file_line_starts = Vec::with_capacity(root_files.len());
        let mut file_sources = Vec::with_capacity(root_files.len());
        let mut file_by_id = FxHashMap::with_capacity_and_hasher(root_files.len(), FxBuildHasher);
        let mut file_by_root_path =
            FxHashMap::with_capacity_and_hasher(root_files.len(), FxBuildHasher);
        let mut known_files = FxHashMap::default();
        for &file in &root_files {
            let bcu_id = BcuFileId::new(u32::try_from(files.len()).expect("files fit u32"));
            let rel_path = artifact_source_path(db, file);
            files.push(rel_path.clone());
            file_line_starts.push(build_line_starts(file.written_text(db)));
            file_sources.push(Some(file));
            file_by_id.insert(file.file_id(db), bcu_id);
            file_by_root_path.insert((file.source_root(db), rel_path), bcu_id);
            known_files.insert(file.file_id(db), file);
        }
        for &pkg_root in visible_packages(db, root) {
            for &file in pkg_root.files(db) {
                known_files.entry(file.file_id(db)).or_insert(file);
            }
        }

        // 2. Local nominal type definitions (classes, enums, interfaces,
        //    recursive aliases), matching `baml_compiler2_emit`'s bucket order.
        let mut local_type_specs = Vec::new();
        let mut type_def_decls = Vec::new();
        let mut local_type_by_head = FxHashMap::default();

        for &file in &root_files {
            for &class_loc in file_classes(db, file) {
                let head = qualify_def(
                    db,
                    Definition::Class(class_loc),
                    &class_data(db, class_loc).name,
                );
                let id = TypeDefId::new(
                    u32::try_from(local_type_specs.len()).expect("type_defs fit u32"),
                );
                local_type_by_head.insert(head.clone(), id);
                type_def_decls.push(head.clone());
                local_type_specs.push(LocalTypeSpec::Class(class_loc, head));
            }
        }
        for &file in &root_files {
            for &enum_loc in file_enums(db, file) {
                let head = qualify_def(
                    db,
                    Definition::Enum(enum_loc),
                    &enum_data(db, enum_loc).name,
                );
                let id = TypeDefId::new(
                    u32::try_from(local_type_specs.len()).expect("type_defs fit u32"),
                );
                local_type_by_head.insert(head.clone(), id);
                type_def_decls.push(head.clone());
                local_type_specs.push(LocalTypeSpec::Enum(enum_loc, head));
            }
        }
        for &file in &root_files {
            for &iface_loc in file_interfaces(db, file) {
                let head = qualify_def(
                    db,
                    Definition::Interface(iface_loc),
                    &interface_data(db, iface_loc).name,
                );
                let id = TypeDefId::new(
                    u32::try_from(local_type_specs.len()).expect("type_defs fit u32"),
                );
                local_type_by_head.insert(head.clone(), id);
                type_def_decls.push(head.clone());
                local_type_specs.push(LocalTypeSpec::Interface(iface_loc, head));
            }
        }
        let mut seen_aliases = FxHashSet::default();
        for &file in &root_files {
            for &alias_loc in file_type_aliases(db, file) {
                let head = qualify_def(
                    db,
                    Definition::TypeAlias(alias_loc),
                    &type_alias_data(db, alias_loc).name,
                );
                if !lowering.aliases.recursive.contains(&head) || !seen_aliases.insert(head.clone())
                {
                    continue;
                }
                let id = TypeDefId::new(
                    u32::try_from(local_type_specs.len()).expect("type_defs fit u32"),
                );
                local_type_by_head.insert(head.clone(), id);
                type_def_decls.push(head.clone());
                local_type_specs.push(LocalTypeSpec::RecursiveAlias(alias_loc, head));
            }
        }

        // 3. Local globals (`let` / `const`), in file order.
        let mut local_lets = Vec::new();
        let mut global_decls = Vec::new();
        let mut global_refs = Vec::new();
        let mut local_global_by_let = FxHashMap::default();
        let mut local_global_by_head = FxHashMap::default();
        for &file in &root_files {
            for &binding in file_lets(db, file) {
                let head = qualify_def(db, Definition::Let(binding), &let_data(db, binding).name);
                let id = GlobalId::new(u32::try_from(local_lets.len()).expect("globals fit u32"));
                local_global_by_let.insert(binding, id);
                local_global_by_head.insert(head.clone(), id);
                global_decls.push(head.clone());
                global_refs.push(DeclRef::Source(binding));
                local_lets.push((binding, head));
            }
        }

        // 4. Local functions: slot-owning functions, then global initializers
        //    in dependency order, then `$init` if the package has globals.
        let mut local_func_specs = Vec::new();
        let mut func_targets = Vec::new();
        let mut local_func_by_loc = FxHashMap::default();
        let declared_funcs: &[FunctionLoc<'db>] = if include_slotless_inline {
            package_functions(db, root)
        } else {
            super::lower::bcu_declared_functions(db, root)
        };
        for &func_loc in declared_funcs {
            let id = FuncId::new(u32::try_from(local_func_specs.len()).expect("funcs fit u32"));
            local_func_by_loc.insert(func_loc, id);
            func_targets.push(ResolvedFunc::Function(DeclRef::Source(func_loc)));
            local_func_specs.push(LocalFuncSpec::Declared(func_loc));
        }

        let init_plan = baml_compiler2_hir_ty::globals::package_global_init_plan(db, root);
        let mut local_init_by_let = FxHashMap::default();
        let mut global_init_order = Vec::with_capacity(init_plan.order.len());
        for &binding in &init_plan.order {
            let global_id = local_global_by_let[&binding];
            let init_fn_id =
                FuncId::new(u32::try_from(local_func_specs.len()).expect("funcs fit u32"));
            local_init_by_let.insert(binding, init_fn_id);
            global_init_order.push((init_fn_id, global_id));
            func_targets.push(ResolvedFunc::GlobalInit(DeclRef::Source(binding)));
            local_func_specs.push(LocalFuncSpec::GlobalInit { binding, global_id });
        }

        let init_func = if !init_plan.order.is_empty() {
            let id = FuncId::new(u32::try_from(local_func_specs.len()).expect("funcs fit u32"));
            func_targets.push(ResolvedFunc::PackageInit(root));
            local_func_specs.push(LocalFuncSpec::PackageInit);
            Some(id)
        } else {
            None
        };

        // 4b. Pre-register 0-arg pure tag builder thunks for every resolved
        //     typed tag on local classes, fields, enums, and variants.
        let mut local_tag_thunk_ids = FxHashMap::default();
        for (type_idx, spec) in local_type_specs.iter().enumerate() {
            let owner = TypeDefId::new(u32::try_from(type_idx).expect("type_defs fit u32"));
            match *spec {
                LocalTypeSpec::Class(class_loc, _) => {
                    let checked = baml_compiler2_hir_ty::tags::checked_class_tags(db, class_loc);
                    for (tag_idx, _) in checked.class_tags.iter().enumerate() {
                        let index = u32::try_from(tag_idx).expect("tag index fits u32");
                        let id = FuncId::new(
                            u32::try_from(local_func_specs.len()).expect("funcs fit u32"),
                        );
                        local_tag_thunk_ids.insert((owner, None, index), id);
                        func_targets.push(ResolvedFunc::TagThunk {
                            root,
                            owner,
                            member: None,
                            index,
                        });
                        local_func_specs.push(LocalFuncSpec::TagThunk {
                            owner,
                            owner_decl: TagOwnerDecl::Class(class_loc),
                            member: None,
                            index,
                        });
                    }
                    for (field_idx, field_tags) in checked.field_tags.iter().enumerate() {
                        let member = Some(u32::try_from(field_idx).expect("field index fits u32"));
                        for (tag_idx, _) in field_tags.iter().enumerate() {
                            let index = u32::try_from(tag_idx).expect("tag index fits u32");
                            let id = FuncId::new(
                                u32::try_from(local_func_specs.len()).expect("funcs fit u32"),
                            );
                            local_tag_thunk_ids.insert((owner, member, index), id);
                            func_targets.push(ResolvedFunc::TagThunk {
                                root,
                                owner,
                                member,
                                index,
                            });
                            local_func_specs.push(LocalFuncSpec::TagThunk {
                                owner,
                                owner_decl: TagOwnerDecl::Class(class_loc),
                                member,
                                index,
                            });
                        }
                    }
                }
                LocalTypeSpec::Enum(enum_loc, _) => {
                    let checked = baml_compiler2_hir_ty::tags::checked_enum_tags(db, enum_loc);
                    for (tag_idx, _) in checked.enum_tags.iter().enumerate() {
                        let index = u32::try_from(tag_idx).expect("tag index fits u32");
                        let id = FuncId::new(
                            u32::try_from(local_func_specs.len()).expect("funcs fit u32"),
                        );
                        local_tag_thunk_ids.insert((owner, None, index), id);
                        func_targets.push(ResolvedFunc::TagThunk {
                            root,
                            owner,
                            member: None,
                            index,
                        });
                        local_func_specs.push(LocalFuncSpec::TagThunk {
                            owner,
                            owner_decl: TagOwnerDecl::Enum(enum_loc),
                            member: None,
                            index,
                        });
                    }
                    for (var_idx, var_tags) in checked.variant_tags.iter().enumerate() {
                        let member = Some(u32::try_from(var_idx).expect("variant index fits u32"));
                        for (tag_idx, _) in var_tags.iter().enumerate() {
                            let index = u32::try_from(tag_idx).expect("tag index fits u32");
                            let id = FuncId::new(
                                u32::try_from(local_func_specs.len()).expect("funcs fit u32"),
                            );
                            local_tag_thunk_ids.insert((owner, member, index), id);
                            func_targets.push(ResolvedFunc::TagThunk {
                                root,
                                owner,
                                member,
                                index,
                            });
                            local_func_specs.push(LocalFuncSpec::TagThunk {
                                owner,
                                owner_decl: TagOwnerDecl::Enum(enum_loc),
                                member,
                                index,
                            });
                        }
                    }
                }
                LocalTypeSpec::Interface(..) | LocalTypeSpec::RecursiveAlias(..) => {}
            }
        }

        // 4c. The same for every tag on a local function. A function with no
        //     slot is never a value, so nothing could read its tags.
        let mut local_function_tag_thunk_ids = FxHashMap::default();
        for &file in root.files(db) {
            for &function in file_tagged_functions(db, file) {
                if !local_func_by_loc.contains_key(&function)
                    || baml_compiler2_hir_ty::inline_analysis::function_uses_call_site(
                        db,
                        DeclRef::Source(function),
                    )
                {
                    continue;
                }
                let checked = baml_compiler2_hir_ty::tags::checked_function_tags(db, function);
                for tag_idx in 0..checked.tags.len() {
                    let index = u32::try_from(tag_idx).expect("tag index fits u32");
                    let id =
                        FuncId::new(u32::try_from(local_func_specs.len()).expect("funcs fit u32"));
                    local_function_tag_thunk_ids.insert((function, index), id);
                    func_targets.push(ResolvedFunc::FunctionTagThunk {
                        function: DeclRef::Source(function),
                        index,
                    });
                    local_func_specs.push(LocalFuncSpec::FunctionTagThunk { function, index });
                }
            }
        }

        Self {
            db,
            root,
            deps: DependencyTable::new(root),
            files,
            file_line_starts,
            foreign_file_owners: Vec::new(),
            file_sources,
            file_by_id,
            file_by_root_path,
            known_files,
            local_type_specs,
            type_def_decls,
            local_type_by_head,
            type_import_by_head: FxHashMap::default(),
            type_imports: Vec::new(),
            local_lets,
            global_decls,
            global_refs,
            local_global_by_let,
            local_global_by_head,
            global_import_by_head: FxHashMap::default(),
            global_imports: Vec::new(),
            local_func_specs,
            func_targets,
            local_func_by_loc,
            local_init_by_let,
            global_init_order,
            init_func,
            local_tag_thunk_ids,
            local_function_tag_thunk_ids,
            func_import_by_ref: FxHashMap::default(),
            func_import_by_key: FxHashMap::default(),
            func_imports: Vec::new(),
        }
    }

    /// Reconstruct a [`ModuleInterner`] seeded with every local and imported
    /// symbol of an existing [`BcuModule`], preserving all existing IDs 1-to-1
    /// so post-pass transformations (such as O2 inlining or standalone
    /// `resolve_dispatches`) can append new imports without shifting existing IDs.
    pub fn from_module(
        db: &'db dyn crate::Db,
        root: SourceRoot,
        module: &BcuModule,
    ) -> Result<Self, BcuResolveError> {
        let resolver = BcuResolver::new(db, root, module)?;
        let mut interner = Self::new_with_slotless(db, root, false);

        // Replay dependency slots in exact order.
        for (idx, &dep_root) in resolver.slot_roots.iter().enumerate().skip(1) {
            let assigned = interner.deps.slot(db, dep_root);
            debug_assert_eq!(
                assigned,
                DepSlot::of_dependency_index(idx - 1),
                "from_module dependency slot order diverged"
            );
        }

        // Replay extra files beyond own package's files.
        interner
            .foreign_file_owners
            .clone_from(&module.foreign_file_owners);
        let own_file_count = interner.files.len();
        for (idx, rel_path) in module.files.iter().enumerate().skip(own_file_count) {
            let bcu_id = BcuFileId::new(u32::try_from(idx).expect("files fit u32"));
            let source_file = resolver.resolve_file(bcu_id);
            interner.files.push(rel_path.clone());
            interner
                .file_line_starts
                .push(module.file_line_starts[idx].clone());
            interner.file_sources.push(source_file);
            if let Some(sf) = source_file {
                interner.file_by_id.entry(sf.file_id(db)).or_insert(bcu_id);
                interner
                    .file_by_root_path
                    .entry((sf.source_root(db), rel_path.clone()))
                    .or_insert(bcu_id);
                interner.known_files.entry(sf.file_id(db)).or_insert(sf);
            } else if let Some((owner, _, _)) = resolver.file_meta(bcu_id) {
                interner
                    .file_by_root_path
                    .entry((owner, rel_path.clone()))
                    .or_insert(bcu_id);
            }
        }

        // Replay type_def imports.
        debug_assert_eq!(
            interner.local_type_specs.len(),
            module.type_defs.local_len()
        );
        for (id, import_ref) in module.type_defs.iter_imports() {
            let decl = resolver
                .resolve_wire_name(import_ref.wire_name())
                .expect("valid type_def import wire name");
            interner.type_def_decls.push(decl.clone());
            interner.type_imports.push(import_ref.clone());
            interner.type_import_by_head.insert(decl, id);
        }

        // Replay global imports.
        debug_assert_eq!(interner.local_lets.len(), module.globals.local_len());
        for (id, import_ref) in module.globals.iter_imports() {
            let decl = resolver
                .resolve_wire_name(import_ref.wire_name())
                .expect("valid global import wire name");
            let global_ref = resolver
                .resolve_global(id)
                .expect("valid global import ref");
            interner.global_decls.push(decl.clone());
            interner.global_refs.push(global_ref);
            interner.global_imports.push(import_ref.clone());
            interner.global_import_by_head.insert(decl, id);
        }

        // Replay func imports (preserving opaque private-helper imports pulled
        // from mounted dependencies' `InlineMirSection` during Step-1 expansion).
        debug_assert_eq!(interner.local_func_specs.len(), module.funcs.local_len());
        for (id, import_key) in module.funcs.iter_imports() {
            let resolved = resolver
                .resolve_func_key(import_key)
                .unwrap_or(ResolvedFunc::OpaqueImport);
            interner.func_targets.push(resolved);
            interner.func_imports.push(import_key.clone());
            interner.func_import_by_key.insert(import_key.clone(), id);
            if let ResolvedFunc::Function(func_ref) = resolved {
                interner.func_import_by_ref.insert(func_ref, id);
            }
        }

        Ok(interner)
    }

    /// Record the current table lengths so a parallel worker can drain and
    /// rewind everything interned while processing one function.
    pub(super) fn checkpoint(&self) -> InternerCheckpoint {
        InternerCheckpoint {
            deps: self.deps.len(),
            files: self.files.len(),
            types: self.type_def_decls.len(),
            globals: self.global_decls.len(),
            funcs: self.func_targets.len(),
        }
    }

    /// Drain every dependency, foreign file, and import added since `cp` into a
    /// `'static + Send` [`ImportDelta`], rewinding this interner back to `cp`
    /// in $O(|\Delta|)$ time.
    pub(super) fn drain_delta(&mut self, cp: InternerCheckpoint) -> ImportDelta {
        let deps = self.deps.drain_roots_from(cp.deps);

        let mut extra_files = Vec::new();
        if self.files.len() > cp.files {
            let drained_paths: Vec<String> = self.files.drain(cp.files..).collect();
            let drained_line_starts: Vec<Vec<u32>> =
                self.file_line_starts.drain(cp.files..).collect();
            let mut drained_owners: FxHashMap<usize, SourceRoot> = FxHashMap::default();
            self.foreign_file_owners.retain(|&(fid, slot)| {
                if fid.as_usize() < cp.files {
                    true
                } else {
                    let owner = match slot.dependency_index() {
                        None => self.root,
                        Some(idx) if idx < cp.deps => self.deps.root_of(slot),
                        Some(idx) => deps[idx - cp.deps],
                    };
                    drained_owners.insert(fid.as_usize(), owner);
                    false
                }
            });
            extra_files.reserve(self.file_sources.len() - cp.files);
            for (offset, ((opt_sf, path), line_starts)) in self
                .file_sources
                .drain(cp.files..)
                .zip(drained_paths)
                .zip(drained_line_starts)
                .enumerate()
            {
                if let Some(sf) = opt_sf {
                    self.file_by_id.remove(&sf.file_id(self.db));
                    self.file_by_root_path
                        .remove(&(sf.source_root(self.db), path));
                    extra_files.push(ExtraFile::Source(sf));
                } else {
                    let owner = drained_owners
                        .get(&(cp.files + offset))
                        .copied()
                        .unwrap_or(self.root);
                    self.file_by_root_path.remove(&(owner, path.clone()));
                    extra_files.push(ExtraFile::Foreign {
                        owner,
                        rel_path: path,
                        line_starts,
                    });
                }
            }
        }

        let mut type_imports = Vec::new();
        if self.type_def_decls.len() > cp.types {
            let import_start = cp.types - self.local_type_specs.len();
            self.type_imports.truncate(import_start);
            type_imports.reserve(self.type_def_decls.len() - cp.types);
            for decl in self.type_def_decls.drain(cp.types..) {
                self.type_import_by_head.remove(&decl);
                type_imports.push(decl);
            }
        }

        let mut global_imports = Vec::new();
        if self.global_decls.len() > cp.globals {
            let import_start = cp.globals - self.local_lets.len();
            self.global_imports.truncate(import_start);
            self.global_refs.truncate(cp.globals);
            global_imports.reserve(self.global_decls.len() - cp.globals);
            for decl in self.global_decls.drain(cp.globals..) {
                self.global_import_by_head.remove(&decl);
                global_imports.push(decl);
            }
        }

        let mut func_imports = Vec::new();
        if self.func_targets.len() > cp.funcs {
            let import_start = cp.funcs - self.local_func_specs.len();
            for target in self.func_targets.drain(cp.funcs..) {
                if let ResolvedFunc::Function(func_ref) = target {
                    self.func_import_by_ref.remove(&func_ref);
                }
            }
            func_imports.reserve(self.func_imports.len() - import_start);
            for key in self.func_imports.drain(import_start..) {
                self.func_import_by_key.remove(&key);
                func_imports.push(key);
            }
        }

        debug_assert_eq!(self.deps.len(), cp.deps);
        debug_assert_eq!(self.files.len(), cp.files);
        debug_assert_eq!(self.type_def_decls.len(), cp.types);
        debug_assert_eq!(self.global_decls.len(), cp.globals);
        debug_assert_eq!(self.func_targets.len(), cp.funcs);

        ImportDelta {
            deps,
            extra_files,
            type_imports,
            global_imports,
            func_imports,
        }
    }

    /// Replay a worker's per-function [`ImportDelta`] into `self` in exact
    /// first-encounter order, returning the O(1) [`DeltaRemap`] table for
    /// rewriting that function's worker-local import IDs (`>= base.*`).
    ///
    /// Dependency slots are replayed first (in slot order) before any import
    /// space, matching `baml_compiler2_emit`'s parallel merge proof: every
    /// package encountered by the function is interned in the exact order the
    /// serial pass interns it, regardless of which import space referenced it.
    pub(super) fn merge_delta(
        &mut self,
        base: InternerCheckpoint,
        delta: ImportDelta,
    ) -> DeltaRemap {
        if delta.is_empty() {
            return DeltaRemap {
                base,
                deps: Vec::new(),
                files: Vec::new(),
                types: Vec::new(),
                globals: Vec::new(),
                funcs: Vec::new(),
                is_identity: true,
                types_identity: true,
            };
        }

        let (deps, deps_identity) = replay(
            delta.deps,
            |offset| DepSlot::of_dependency_index(base.deps + offset),
            |dep_root| self.deps.slot(self.db, dep_root),
        );
        let (files, files_identity) = replay(
            delta.extra_files,
            |offset| BcuFileId::new(u32::try_from(base.files + offset).expect("files fit u32")),
            |extra| match extra {
                ExtraFile::Source(sf) => self.intern_file(sf),
                ExtraFile::Foreign {
                    owner,
                    rel_path,
                    line_starts,
                } => self.intern_foreign_file_entry(owner, rel_path, line_starts),
            },
        );
        let (types, types_identity) = replay(
            delta.type_imports,
            |offset| TypeDefId::new(u32::try_from(base.types + offset).expect("type_defs fit u32")),
            |decl| self.intern_type_def(&decl),
        );
        let (globals, globals_identity) = replay(
            delta.global_imports,
            |offset| GlobalId::new(u32::try_from(base.globals + offset).expect("globals fit u32")),
            |decl| self.intern_global_decl(&decl),
        );
        let is_identity = deps_identity && files_identity && types_identity && globals_identity;

        let mut remap = DeltaRemap {
            base,
            deps,
            files,
            types,
            globals,
            funcs: Vec::with_capacity(delta.func_imports.len()),
            is_identity,
            types_identity,
        };

        for (offset, worker_key) in delta.func_imports.into_iter().enumerate() {
            let expected = FuncId::new(u32::try_from(base.funcs + offset).expect("funcs fit u32"));
            let main_key = remap_func_key_with_delta(&worker_key, &remap);
            let mapped = self.intern_remapped_func_key(main_key);
            if mapped != expected {
                remap.is_identity = false;
            }
            remap.funcs.push(mapped);
        }

        remap
    }

    pub(super) fn intern_global_decl(&mut self, decl: &DeclName) -> GlobalId {
        if decl.root() == self.root {
            return *self.local_global_by_head.get(decl).unwrap_or_else(|| {
                panic!(
                    "local global `{}` was not pre-registered in ModuleInterner",
                    decl.name()
                )
            });
        }
        if let Some(&id) = self.global_import_by_head.get(decl) {
            return id;
        }
        let global_ref = resolve_global_by_decl(self.db, decl)
            .unwrap_or_else(|| panic!("merge_delta: unresolved imported global `{}`", decl.name()));
        self.intern_global_by_head(decl, global_ref)
    }

    pub(crate) fn intern_remapped_func_key(&mut self, key: FuncKey) -> FuncId {
        if let Some(&id) = self.func_import_by_key.get(&key) {
            return id;
        }
        let target = resolve_func_key_with(
            self,
            |slot| {
                let valid = match slot.dependency_index() {
                    None => true,
                    Some(idx) => idx < self.deps.len(),
                };
                valid.then(|| self.deps.root_of(slot))
            },
            &key,
        )
        .unwrap_or(ResolvedFunc::OpaqueImport);
        let id = self.intern_imported_func_key(key, target);
        if let ResolvedFunc::Function(func_ref) = target {
            self.func_import_by_ref.insert(func_ref, id);
        }
        id
    }

    pub(crate) fn intern_dep_slot(&mut self, target: SourceRoot) -> DepSlot {
        self.deps.slot(self.db, target)
    }

    pub(crate) fn intern_foreign_file_entry(
        &mut self,
        owner: SourceRoot,
        rel_path: String,
        line_starts: Vec<u32>,
    ) -> BcuFileId {
        if let Some(&id) = self.file_by_root_path.get(&(owner, rel_path.clone())) {
            return id;
        }
        let id = BcuFileId::new(u32::try_from(self.files.len()).expect("files fit u32"));
        self.files.push(rel_path.clone());
        self.file_line_starts.push(line_starts);
        if owner != self.root {
            let dep = self.deps.slot(self.db, owner);
            self.foreign_file_owners.push((id, dep));
        }
        self.file_sources.push(None);
        self.file_by_root_path.insert((owner, rel_path), id);
        id
    }

    /// Look up the local [`FuncId`] of a declared function in this package.
    pub fn local_func_id(&self, loc: FunctionLoc<'db>) -> Option<FuncId> {
        self.local_func_by_loc.get(&loc).copied()
    }

    /// Intern a [`SourceFile`] into [`BcuFileId`].
    pub(crate) fn intern_file(&mut self, file: SourceFile) -> BcuFileId {
        let fid = file.file_id(self.db);
        if let Some(&id) = self.file_by_id.get(&fid) {
            return id;
        }
        let file_root = file.source_root(self.db);
        let rel_path = artifact_source_path(self.db, file);
        debug_assert!(
            !self
                .file_by_root_path
                .contains_key(&(file_root, rel_path.clone())),
            "artifact_source_path collision `{rel_path}` within package `{}` across distinct FileIds",
            baml_compiler2_hir::package::package_label(self.db, file_root),
        );
        let id = BcuFileId::new(u32::try_from(self.files.len()).expect("files fit u32"));
        self.files.push(rel_path.clone());
        self.file_line_starts
            .push(build_line_starts(file.written_text(self.db)));
        if file_root != self.root {
            let dep = self.deps.slot(self.db, file_root);
            self.foreign_file_owners.push((id, dep));
        }
        self.file_sources.push(Some(file));
        self.file_by_id.insert(fid, id);
        self.file_by_root_path.insert((file_root, rel_path), id);
        self.known_files.entry(fid).or_insert(file);
        id
    }

    /// Intern a `baml_base::Span` into a [`BcuSpan`], returning `None` for
    /// sentinel/fake spans.
    pub(crate) fn intern_span(&mut self, span: Span) -> Option<BcuSpan> {
        if span.file_id == FileId::sentinel() {
            return None;
        }
        let file = if let Some(&id) = self.file_by_id.get(&span.file_id) {
            id
        } else if let Some(&source_file) = self.known_files.get(&span.file_id) {
            self.intern_file(source_file)
        } else {
            let found = self
                .db
                .source_roots()
                .roots(self.db)
                .iter()
                .flat_map(|&r| r.files(self.db).iter().copied())
                .find(|&f| f.file_id(self.db) == span.file_id)?;
            self.intern_file(found)
        };
        // Artifacts have the places of the file on disk.
        let range = self.file_sources[file.as_usize()]
            .map_or(span.range, |file| file.written_range(self.db, span.range));
        Some(BcuSpan::new(
            file,
            u32::from(range.start()),
            u32::from(range.end()),
        ))
    }

    /// Intern any nominal type declaration head (`Class`, `Enum`, `Interface`,
    /// or recursive `TypeAlias`) into [`TypeDefId`].
    pub(crate) fn intern_type_def(&mut self, head: &DeclName) -> TypeDefId {
        if head.root() == self.root {
            return *self.local_type_by_head.get(head).unwrap_or_else(|| {
                panic!(
                    "local type `{}` was not pre-registered in ModuleInterner",
                    head.name()
                )
            });
        }
        if let Some(&id) = self.type_import_by_head.get(head) {
            return id;
        }
        let slot = self.deps.slot(self.db, head.root());
        let wire = WireName::qualified(slot, head.namespace().clone(), head.name().clone());
        let raw = u32::try_from(self.local_type_specs.len() + self.type_imports.len())
            .expect("type_defs fit u32");
        let id = TypeDefId::new(raw);
        self.type_def_decls.push(head.clone());
        self.type_imports.push(TypeDefRef::new(wire));
        self.type_import_by_head.insert(head.clone(), id);
        id
    }

    /// Intern a [`ClassRef`] into [`TypeDefId`].
    pub(crate) fn intern_class(&mut self, class: ClassRef<'db>) -> TypeDefId {
        let head = layout::class_head(self.db, class);
        self.intern_type_def(&head)
    }

    /// Intern an [`EnumRef`] into [`TypeDefId`].
    pub(crate) fn intern_enum(&mut self, enum_ref: EnumRef<'db>) -> TypeDefId {
        let head = layout::enum_head(self.db, enum_ref);
        self.intern_type_def(&head)
    }

    /// Intern an [`InterfaceRef`] into [`TypeDefId`].
    pub(crate) fn intern_interface(&mut self, interface: InterfaceRef<'db>) -> TypeDefId {
        let head = layout::interface_head(self.db, interface);
        self.intern_type_def(&head)
    }

    /// Intern a top-level global (`HirGlobalRef`) into [`GlobalId`].
    pub(crate) fn intern_global(&mut self, global: HirGlobalRef<'db>) -> GlobalId {
        match global {
            DeclRef::Source(binding) => {
                if let Some(&id) = self.local_global_by_let.get(&binding) {
                    return id;
                }
                let head = qualify_def(
                    self.db,
                    Definition::Let(binding),
                    &let_data(self.db, binding).name,
                );
                self.intern_global_by_head(&head, global)
            }
            DeclRef::External(binding) => {
                let head = binding.head(self.db).clone();
                self.intern_global_by_head(&head, global)
            }
        }
    }

    fn intern_global_by_head(&mut self, head: &DeclName, global: HirGlobalRef<'db>) -> GlobalId {
        if head.root() == self.root {
            return *self.local_global_by_head.get(head).unwrap_or_else(|| {
                panic!(
                    "local global `{}` was not pre-registered in ModuleInterner",
                    head.name()
                )
            });
        }
        if let Some(&id) = self.global_import_by_head.get(head) {
            return id;
        }
        let slot = self.deps.slot(self.db, head.root());
        let wire = WireName::qualified(slot, head.namespace().clone(), head.name().clone());
        let raw = u32::try_from(self.local_lets.len() + self.global_imports.len())
            .expect("globals fit u32");
        let id = GlobalId::new(raw);
        self.global_decls.push(head.clone());
        self.global_refs.push(global);
        self.global_imports.push(baml_bcu::GlobalRef::new(wire));
        self.global_import_by_head.insert(head.clone(), id);
        id
    }

    /// Intern a callable ([`FunctionRef`]) into [`FuncId`].
    pub(crate) fn intern_func(&mut self, func: FunctionRef<'db>) -> FuncId {
        if let DeclRef::Source(func_loc) = func
            && let Some(&id) = self.local_func_by_loc.get(&func_loc)
        {
            return id;
        }
        if let Some(&id) = self.func_import_by_ref.get(&func) {
            return id;
        }
        let key = match func {
            DeclRef::Source(func_loc) => {
                debug_assert!(
                    file_package(self.db, func_loc.file(self.db)).root != self.root,
                    "local function `{}` was not pre-registered in ModuleInterner",
                    function_data(self.db, func_loc).name
                );
                self.source_func_key(func_loc)
            }
            DeclRef::External(ext_fn) => self.extern_func_key(ext_fn),
        };
        let id = self.intern_imported_func_key(key, ResolvedFunc::Function(func));
        if self.func_targets[id.as_usize()] == ResolvedFunc::Function(func) {
            self.func_import_by_ref.insert(func, id);
        }
        id
    }

    /// Intern a global initializer (`LetLoc`) into [`FuncId`].
    pub(crate) fn intern_global_init(&mut self, binding: LetLoc<'db>) -> FuncId {
        if let Some(&id) = self.local_init_by_let.get(&binding) {
            return id;
        }
        let global_id = self.intern_global(DeclRef::Source(binding));
        self.intern_imported_func_key(
            FuncKey::GlobalInit(global_id),
            ResolvedFunc::GlobalInit(DeclRef::Source(binding)),
        )
    }

    /// Intern any [`ResolvedFunc`] into [`FuncId`].
    pub(crate) fn intern_resolved_func(&mut self, target: ResolvedFunc<'db>) -> FuncId {
        match target {
            ResolvedFunc::Function(func_ref) => self.intern_func(func_ref),
            ResolvedFunc::GlobalInit(DeclRef::Source(binding)) => self.intern_global_init(binding),
            ResolvedFunc::GlobalInit(global_ref @ DeclRef::External(_)) => {
                let global_id = self.intern_global(global_ref);
                self.intern_imported_func_key(
                    FuncKey::GlobalInit(global_id),
                    ResolvedFunc::GlobalInit(global_ref),
                )
            }
            ResolvedFunc::PackageInit(root) => {
                assert_eq!(root, self.root, "cannot reference a foreign $init");
                self.init_func.expect("package has $init")
            }
            ResolvedFunc::TestInit(root) => {
                unreachable!(
                    "unexpected TestInit reference for {}",
                    baml_compiler2_hir::package::package_label(self.db, root)
                )
            }
            ResolvedFunc::TagThunk { .. }
            | ResolvedFunc::FunctionTagThunk { .. }
            | ResolvedFunc::OpaqueImport => {
                unreachable!("tag thunks and opaque imports are referenced by FuncId directly")
            }
        }
    }

    fn intern_imported_func_key(&mut self, key: FuncKey, target: ResolvedFunc<'db>) -> FuncId {
        if let Some(&id) = self.func_import_by_key.get(&key) {
            return id;
        }
        let raw = u32::try_from(self.local_func_specs.len() + self.func_imports.len())
            .expect("funcs fit u32");
        let id = FuncId::new(raw);
        self.func_targets.push(target);
        self.func_imports.push(key.clone());
        self.func_import_by_key.insert(key, id);
        id
    }

    pub(super) fn source_func_key(&mut self, func_loc: FunctionLoc<'db>) -> FuncKey {
        let db = self.db;
        let name = function_data(db, func_loc).name.clone();
        match method_owner(db, func_loc) {
            None => {
                let head = qualify_def(db, Definition::Function(func_loc), &name);
                let slot = self.deps.slot(db, head.root());
                FuncKey::Free(WireName::qualified(
                    slot,
                    head.namespace().clone(),
                    head.name().clone(),
                ))
            }
            Some(MethodOwner::Class(class_loc)) => {
                let class = self.intern_class(DeclRef::Source(class_loc));
                FuncKey::Method { class, name }
            }
            Some(MethodOwner::Interface(iface_loc)) => {
                let interface = self.intern_interface(DeclRef::Source(iface_loc));
                FuncKey::InterfaceDefault { interface, name }
            }
            Some(MethodOwner::Impl(block)) => {
                if baml_compiler2_hir::item_data::impl_block_data(db, block).is_default {
                    let iface_name = &baml_compiler2_hir_ty::impls::impl_facts(db, block)
                        .resolved()
                        .unwrap_or_else(|| {
                            unreachable!(
                                "an accepted `default implements` block has resolved facts"
                            )
                        })
                        .interface
                        .name;
                    let interface = self.intern_type_def(iface_name);
                    return FuncKey::DefaultImplMethod { interface, name };
                }
                let body_root = file_package(db, block.file(db)).root;
                let slot = self.deps.slot(db, body_root);
                let decl_key = decl_impl_key_for_source_block(db, block).unwrap_or_else(|| {
                    unreachable!("an accepted `implements` block has resolved facts")
                });
                let impl_key = self.intern_decl_impl_key(&decl_key);
                FuncKey::ImplMethod {
                    slot,
                    impl_key: Box::new(impl_key),
                    name,
                }
            }
        }
    }

    fn extern_func_key(&mut self, row: ExternFunctionLoc<'db>) -> FuncKey {
        let db = self.db;
        match row.addr(db) {
            ExternRowAddr::Declared(target) => match target {
                ExternalCallTarget::Free { function } => {
                    let slot = self.deps.slot(db, function.root());
                    FuncKey::Free(WireName::qualified(
                        slot,
                        function.namespace().clone(),
                        function.name().clone(),
                    ))
                }
                ExternalCallTarget::Method { class, name } => {
                    let class_id = self.intern_type_def(class);
                    FuncKey::Method {
                        class: class_id,
                        name: name.clone(),
                    }
                }
                ExternalCallTarget::Interface { interface, method } => {
                    let iface_id = self.intern_type_def(interface);
                    FuncKey::InterfaceDefault {
                        interface: iface_id,
                        name: method.clone(),
                    }
                }
            },
            ExternRowAddr::ImplProvided {
                package,
                identity,
                method,
            } => {
                let slot = self.deps.slot(db, *package);
                let decl_key = decl_impl_key_from_identity(db, *package, identity);
                let impl_key = self.intern_decl_impl_key(&decl_key);
                FuncKey::ImplMethod {
                    slot,
                    impl_key: Box::new(impl_key),
                    name: method.clone(),
                }
            }
            ExternRowAddr::DefaultImplProvided { interface, method } => {
                let iface_id = self.intern_type_def(interface);
                FuncKey::DefaultImplMethod {
                    interface: iface_id,
                    name: method.clone(),
                }
            }
        }
    }

    fn intern_decl_impl_key(&mut self, key: &DeclImplKey) -> bcu_mir::ImplKey {
        bcu_mir::ImplKey {
            interface: self.intern_type_def(&key.interface),
            for_ty_pattern: self.intern_template(&key.for_ty_pattern),
            interface_args: key
                .interface_args
                .iter()
                .map(|arg| self.intern_template(arg))
                .collect(),
            generic_param_bounds: key
                .generic_param_bounds
                .iter()
                .map(|bounds| bounds.iter().map(|b| self.intern_decl_bound(b)).collect())
                .collect(),
        }
    }

    fn intern_decl_bound(&mut self, bound: &DeclBound) -> bcu_mir::RuntimeInterfaceBound {
        bcu_mir::RuntimeInterfaceBound {
            interface: self.intern_type_def(&bound.interface),
            args: bound.args.iter().map(|t| self.intern_template(t)).collect(),
            assoc: bound
                .assoc
                .iter()
                .map(|(n, t)| (n.clone(), self.intern_template(t)))
                .collect(),
        }
    }

    // ── Type conversion helpers ─────────────────────────────────────────────

    pub(crate) fn intern_runtime_ty(
        &mut self,
        ty: &baml_type::RuntimeTy<DeclName>,
    ) -> bcu_mir::RuntimeTy {
        ty.map_heads(&mut |decl: &DeclName| self.intern_type_def(decl))
    }

    pub(crate) fn intern_realized_ty(
        &mut self,
        ty: &baml_type::RealizedTy<DeclName>,
    ) -> bcu_mir::RealizedTy {
        ty.map_heads(&mut |decl: &DeclName| self.intern_type_def(decl))
    }

    pub(crate) fn intern_template(
        &mut self,
        ty: &baml_type::TyTemplate<DeclName>,
    ) -> bcu_mir::TyTemplate {
        ty.map_heads(&mut |decl: &DeclName| self.intern_type_def(decl))
    }

    pub(crate) fn intern_template_interface(
        &mut self,
        iface: &baml_type::TyTemplateInterface<DeclName>,
    ) -> bcu_mir::TyTemplateInterface {
        iface.map_heads(&mut |decl: &DeclName| self.intern_type_def(decl))
    }

    pub(crate) fn intern_runtime_interface(
        &mut self,
        iface: &baml_type::RuntimeInterface<DeclName>,
    ) -> bcu_mir::RuntimeInterface {
        iface.map_heads(&mut |decl: &DeclName| self.intern_type_def(decl))
    }

    // ── Local declaration builders ──────────────────────────────────────────

    /// The typed tags of the local function `function`, each with the thunk
    /// registered for it.
    pub(super) fn build_function_tags(&mut self, function: FunctionLoc<'db>) -> Vec<LocalTagEntry> {
        if baml_compiler2_hir::item_data::function_tags(self.db, function)
            .tags
            .is_empty()
        {
            return Vec::new();
        }
        baml_compiler2_hir_ty::tags::checked_function_tags(self.db, function)
            .tags
            .iter()
            .enumerate()
            .filter_map(|(tag_idx, resolved)| {
                let index = u32::try_from(tag_idx).expect("tag idx fits u32");
                let thunk = *self.local_function_tag_thunk_ids.get(&(function, index))?;
                Some(LocalTagEntry {
                    tag_class: self.intern_type_def(&resolved.tag_class),
                    thunk,
                })
            })
            .collect()
    }

    pub(super) fn build_local_class_decl(
        &mut self,
        owner: TypeDefId,
        class_loc: ClassLoc<'db>,
        lowering: &RuntimeLowering<'_>,
    ) -> LocalClassDecl {
        let db = self.db;
        let class = class_data(db, class_loc);
        let checked_tags = baml_compiler2_hir_ty::tags::checked_class_tags(db, class_loc);
        let class_st = baml_compiler2_hir_ty::tags::stdlib_class_tags(db, &checked_tags.class_tags);
        let class_generic_params = baml_compiler2_hir_ty::lower::class_generic_frame(db, class_loc);
        let fields_data = runtime_fields(class);
        let resolved_fields = baml_compiler2_hir_ty::lower::resolve_class_fields(db, class_loc);
        debug_assert_eq!(resolved_fields.len(), class.fields.len());

        let fields = fields_data
            .iter()
            .map(|&(index, field)| {
                let (_, tir_ty) = &resolved_fields[index];
                let field_ty = lowering.convert(tir_ty);
                let field_template = tir2_to_template(tir_ty, lowering, &class_generic_params);
                let member = Some(u32::try_from(index).expect("field index fits u32"));
                let raw_field_tags = checked_tags
                    .field_tags
                    .get(index)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let field_st = baml_compiler2_hir_ty::tags::stdlib_field_tags(db, raw_field_tags);
                let tags = raw_field_tags
                    .iter()
                    .enumerate()
                    .map(|(tag_idx, resolved)| LocalTagEntry {
                        tag_class: self.intern_type_def(&resolved.tag_class),
                        thunk: self.local_tag_thunk_ids[&(
                            owner,
                            member,
                            u32::try_from(tag_idx).expect("tag idx fits u32"),
                        )],
                    })
                    .collect();
                LocalClassField {
                    name: field.name.clone(),
                    ty: self.intern_runtime_ty(&field_ty),
                    template: self.intern_template(&field_template),
                    description: field_st.description,
                    alias: field_st.alias,
                    docstring: field.docstring.clone(),
                    skip: field_st.skip,
                    stream_done: field_st.stream_done,
                    must_exist: field_st.must_exist,
                    json_rename: field_st.json_rename,
                    json_flatten: field_st.json_flatten,
                    json_fallback: field_st.json_fallback,
                    json_omit_null: class_st.json_omit_nulls
                        && baml_compiler2_hir_ty::json_attrs::is_optional(db, tir_ty),
                    redact: field_st.redact,
                    tags,
                }
            })
            .collect();

        let class_tags = checked_tags
            .class_tags
            .iter()
            .enumerate()
            .map(|(tag_idx, resolved)| LocalTagEntry {
                tag_class: self.intern_type_def(&resolved.tag_class),
                thunk: self.local_tag_thunk_ids[&(
                    owner,
                    None,
                    u32::try_from(tag_idx).expect("tag idx fits u32"),
                )],
            })
            .collect();

        let mut methods = Vec::new();
        for &method in &class.methods {
            if owns_no_slot(db, method)
                || baml_compiler2_hir_ty::inline_analysis::function_uses_call_site(
                    db,
                    DeclRef::Source(method),
                )
            {
                continue;
            }
            let func_id = self.intern_func(DeclRef::Source(method));
            methods.push((function_data(db, method).name.clone(), func_id));
        }
        let cleanup = layout::class_cleanup_method(db, class_loc)
            .filter(|&method| !owns_no_slot(db, method))
            .map(|method| self.intern_func(DeclRef::Source(method)));

        LocalClassDecl {
            fields,
            description: class_st.description,
            alias: class_st.alias,
            docstring: class.docstring.clone(),
            stream_done: class_st.stream_done,
            redact: class_st.redact,
            is_panic: layout::class_is_panic(db, DeclRef::Source(class_loc)),
            declared_crossing: layout::class_crossing(db, DeclRef::Source(class_loc)),
            media: layout::class_media(db, class_loc),
            rust_type__vm_only: class.rust_type,
            rust: class.rust_type.map(|_| baml_bcu::RustClassMeta {
                crate_name: class.rust_crate.clone(),
            }),
            generic_param_count: u32::try_from(class.generic_params.len())
                .expect("generic_param_count fits u32"),
            methods,
            cleanup,
            tags: class_tags,
        }
    }

    pub(super) fn build_local_enum_decl(
        &mut self,
        owner: TypeDefId,
        enum_loc: EnumLoc<'db>,
    ) -> LocalEnumDecl {
        let enm = enum_data(self.db, enum_loc);
        let checked_tags = baml_compiler2_hir_ty::tags::checked_enum_tags(self.db, enum_loc);
        let enum_st =
            baml_compiler2_hir_ty::tags::stdlib_enum_tags(self.db, &checked_tags.enum_tags);
        let variants = enm
            .variants
            .iter()
            .enumerate()
            .map(|(index, variant)| {
                let member = Some(u32::try_from(index).expect("variant index fits u32"));
                let raw_var_tags = checked_tags
                    .variant_tags
                    .get(index)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let var_st =
                    baml_compiler2_hir_ty::tags::stdlib_variant_tags(self.db, raw_var_tags);
                let tags = raw_var_tags
                    .iter()
                    .enumerate()
                    .map(|(tag_idx, resolved)| LocalTagEntry {
                        tag_class: self.intern_type_def(&resolved.tag_class),
                        thunk: self.local_tag_thunk_ids[&(
                            owner,
                            member,
                            u32::try_from(tag_idx).expect("tag idx fits u32"),
                        )],
                    })
                    .collect();
                LocalEnumVariant {
                    name: variant.name.clone(),
                    description: var_st.description,
                    alias: var_st.alias,
                    docstring: variant.docstring.clone(),
                    skip: var_st.skip,
                    json_rename: var_st.json_rename,
                    tags,
                }
            })
            .collect();
        let enum_tags = checked_tags
            .enum_tags
            .iter()
            .enumerate()
            .map(|(tag_idx, resolved)| LocalTagEntry {
                tag_class: self.intern_type_def(&resolved.tag_class),
                thunk: self.local_tag_thunk_ids[&(
                    owner,
                    None,
                    u32::try_from(tag_idx).expect("tag idx fits u32"),
                )],
            })
            .collect();
        LocalEnumDecl {
            variants,
            description: enum_st.description,
            alias: enum_st.alias,
            docstring: enm.docstring.clone(),
            tags: enum_tags,
        }
    }

    pub(super) fn build_local_interface_decl(
        &mut self,
        iface_loc: InterfaceLoc<'db>,
        head: &DeclName,
        lowering: &RuntimeLowering<'_>,
    ) -> LocalInterfaceDecl {
        let db = self.db;
        let interface = interface_data(db, iface_loc);

        let to_runtime = |ty: &baml_type::Ty| -> baml_type::RuntimeTy<DeclName> {
            baml_type::lower_to_runtime(ty, lowering.aliases).unwrap_or_else(|e| {
                unreachable!(
                    "interface `{}` declares a non-runtime type: {e:?}",
                    lowering.wire(head)
                )
            })
        };
        let to_runtime_interface = |constraint: &baml_type::Interface| {
            baml_type::RuntimeInterface::new(
                constraint.name.clone(),
                constraint.generics.iter().map(to_runtime).collect(),
                constraint
                    .associated_types
                    .iter()
                    .map(|(name, ty)| (name.clone(), to_runtime(ty)))
                    .collect(),
            )
        };

        let declared_params =
            baml_compiler2_hir_ty::lower::interface_declared_params(db, iface_loc);
        let param_bounds =
            baml_compiler2_hir_ty::interfaces::interface_declared_param_bounds(db, iface_loc);
        let args_decl: Vec<(Name, Vec<baml_type::RuntimeInterface<DeclName>>)> = interface
            .generic_params
            .iter()
            .zip(&declared_params)
            .map(|(declared, param)| {
                let bounds = param_bounds
                    .get(param)
                    .map(|bounds| bounds.iter().map(to_runtime_interface).collect())
                    .unwrap_or_default();
                (declared.name.clone(), bounds)
            })
            .collect();

        let requires_ctx = baml_compiler2_hir_ty::lower::lower_ctx_for_file(db, iface_loc.file(db))
            .with_frame(baml_compiler2_hir_ty::lower::interface_frame(db, iface_loc))
            .with_bounds(baml_compiler2_hir_ty::lower::interface_scope_bounds(
                db, iface_loc,
            ));
        let requires_decl: Vec<baml_type::RuntimeInterface<DeclName>> = interface
            .requires
            .iter()
            .filter_map(|&id| {
                baml_compiler2_hir_ty::lower::reject_holes(&requires_ctx.lower_type_ref_at(
                    &interface.type_refs,
                    id,
                    baml_compiler2_hir_ty::lower::TypePosition::ConstraintHead,
                ))
                .as_interface()
                .map(|constraint| to_runtime_interface(&constraint))
            })
            .collect();

        let assoc_decl: Vec<(Name, Option<baml_type::RuntimeInterface<DeclName>>)> = interface
            .associated_types
            .iter()
            .map(|at| {
                let bound = baml_compiler2_hir_ty::lower::interface_assoc_bound(
                    db,
                    iface_loc,
                    at.name.clone(),
                )
                .0
                .as_ref()
                .and_then(baml_type::Ty::as_interface)
                .map(|bound| to_runtime_interface(&bound));
                (at.name.clone(), bound)
            })
            .collect();

        let fields_decl: Vec<(Name, baml_type::RuntimeTy<DeclName>, Option<String>)> =
            baml_compiler2_hir_ty::interfaces::resolve_interface_fields(db, iface_loc)
                .fields
                .iter()
                .zip(&interface.fields)
                .map(|((name, ty), declared)| {
                    (name.clone(), to_runtime(ty), declared.docstring.clone())
                })
                .collect();

        let (required, defaults): (Vec<_>, Vec<_>) = interface
            .methods
            .iter()
            .copied()
            .partition(|&method| is_required_interface_method(db, method));

        let mut methods = Vec::with_capacity(required.len() + defaults.len());
        for method in required.into_iter().chain(defaults) {
            let sig = baml_compiler2_hir_ty::lower::function_signature(db, method);
            let mut method_args = Vec::new();
            let mut method_kwargs = Vec::new();
            for param in &sig.params {
                if param.name.as_str() == "self" {
                    continue;
                }
                let ty = self.intern_runtime_ty(&to_runtime(&param.ty));
                if param.has_default {
                    method_kwargs.push((param.name.clone(), ty));
                } else {
                    method_args.push(ty);
                }
            }
            let returns = self.intern_runtime_ty(&to_runtime(&sig.ret));
            let errors = self.intern_runtime_ty(&to_runtime(&sig.throws));
            let default = if !is_required_interface_method(db, method) && !owns_no_slot(db, method)
            {
                Some(self.intern_func(DeclRef::Source(method)))
            } else {
                None
            };
            methods.push(LocalInterfaceMethod {
                name: function_data(db, method).name.clone(),
                args: method_args,
                kwargs: method_kwargs,
                returns,
                errors,
                default,
            });
        }

        let tuple_compare_default = is_compare_interface(db, head).then(|| {
            let native = baml_compiler2_hir_ty::callable::lang_function(
                db,
                baml_base::LangPackage::Baml,
                &[],
                "_compare_structural_default",
            )
            .expect("baml.ops.Compare has its tuple comparison helper");
            self.intern_func(native)
        });

        let default_impl =
            baml_compiler2_hir_ty::impls::interface_default_impl(db, head).map(|def_impl| {
                match def_impl {
                    baml_compiler2_hir_ty::impls::DefaultImplRef::Source(block) => {
                        let data = baml_compiler2_hir::item_data::impl_block_data(db, block);
                        data.methods
                            .iter()
                            .map(|&m| {
                                let name = function_data(db, m).name.clone();
                                let func_id = self.intern_func(DeclRef::Source(m));
                                (name, func_id)
                            })
                            .collect()
                    }
                    baml_compiler2_hir_ty::impls::DefaultImplRef::External(_) => {
                        unreachable!("local interface cannot have external default impl")
                    }
                }
            });

        let args = args_decl
            .into_iter()
            .map(|(name, bounds)| {
                let bounds = bounds
                    .iter()
                    .map(|b| self.intern_runtime_interface(b))
                    .collect();
                (name, bounds)
            })
            .collect();
        let requires = requires_decl
            .iter()
            .map(|b| self.intern_runtime_interface(b))
            .collect();
        let assoc = assoc_decl
            .into_iter()
            .map(|(name, b)| (name, b.as_ref().map(|b| self.intern_runtime_interface(b))))
            .collect();
        let fields = fields_decl
            .into_iter()
            .map(|(name, ty, docstring)| LocalInterfaceField {
                name,
                ty: self.intern_runtime_ty(&ty),
                docstring,
            })
            .collect();

        LocalInterfaceDecl {
            args,
            requires,
            assoc,
            fields,
            methods,
            tuple_compare_default,
            default_impl,
            in_class_only: interface.in_class_only,
        }
    }

    pub(super) fn build_local_alias_decl(
        &mut self,
        head: &DeclName,
        lowering: &RuntimeLowering<'_>,
    ) -> Result<bcu_mir::RealizedTy, MirInternalError> {
        let value = lowering.convert(&lowering.aliases.aliases[head]);
        let definition =
            baml_type::RealizedTy::<DeclName>::try_from(&value).map_err(|e| MirInternalError {
                message: format!(
                    "type alias `{}` lowered to a non-realized type (`{}`)",
                    lowering.wire(head).render_dotted(false),
                    e.variant,
                ),
                span: None,
            })?;
        Ok(self.intern_realized_ty(&definition))
    }
}

impl<'db> BcuLookup<'db> for ModuleInterner<'db> {
    fn db(&self) -> &'db dyn crate::Db {
        self.db
    }

    fn root(&self) -> SourceRoot {
        self.root
    }

    fn resolve_type_def(&self, id: TypeDefId) -> Option<DeclName> {
        self.type_def_decls.get(id.as_usize()).cloned()
    }

    fn find_type_def(&self, decl: &DeclName) -> Option<TypeDefId> {
        if decl.root() == self.root {
            self.local_type_by_head.get(decl).copied()
        } else {
            self.type_import_by_head.get(decl).copied()
        }
    }

    fn resolve_global_name(&self, id: GlobalId) -> Option<DeclName> {
        self.global_decls.get(id.as_usize()).cloned()
    }

    fn resolve_global(&self, id: GlobalId) -> Option<HirGlobalRef<'db>> {
        self.global_refs.get(id.as_usize()).copied()
    }

    fn resolve_func(&self, id: FuncId) -> Option<ResolvedFunc<'db>> {
        self.func_targets.get(id.as_usize()).copied()
    }

    fn resolve_file(&self, file: BcuFileId) -> Option<SourceFile> {
        self.file_sources.get(file.as_usize()).copied().flatten()
    }

    fn resolve_span(&self, span: BcuSpan) -> Option<Span> {
        let source_file = self.resolve_file(span.file)?;
        Some(Span::new(
            source_file.file_id(self.db),
            text_size::TextRange::new(span.start.into(), span.end.into()),
        ))
    }
}

/// Build the byte-offset table of line starts (`[0, pos_after_nl_1, ...]`).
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
