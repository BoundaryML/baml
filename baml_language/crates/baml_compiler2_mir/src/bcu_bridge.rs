//! Bridge between Salsa-bound MIR/HIR/TIR queries and Salsa-free [`BcuModule`].
//!
//! This module implements Commit 2a of the `.bcu` rollout:
//! - [`ModuleInterner`]: deterministic, local-first symbol interning into
//!   `TypeDefId`, `GlobalId`, `FuncId`, `BcuFileId`, `BcuSpan`, and `DepSlot`.
//! - [`lower_package_to_bcu`]: lossless 1-to-1 package lowering to a validated
//!   [`BcuModule`] containing all local type metadata, globals, MIR bodies,
//!   lambdas, `implements` rules, global initializer order, and `$init`.
//! - [`BcuResolver`]: reverse mapping from `(&BcuModule, db, root)` back to
//!   `SourceRoot`, `SourceFile`, `baml_base::Span`, `DeclName`, `ClassRef`,
//!   `EnumRef`, `InterfaceRef`, `AliasRef`, `GlobalRef`, and `FunctionRef`.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use baml_base::{FileId, Name, SourceFile, SourceRoot, SourceRootKind, Span};
use baml_bcu::{
    BcuFileId, BcuModule, BcuSpan, COMPILER_VERSION, FuncId, FuncKey, GlobalId, LocalClassDecl,
    LocalClassField, LocalEnumDecl, LocalEnumVariant, LocalFunc, LocalGlobal, LocalInterfaceDecl,
    LocalInterfaceField, LocalInterfaceMethod, LocalTypeDecl, LocalTypeDef, SymbolTable,
    TableEntry, TypeDefId, TypeDefRef,
    mir::{self as bcu_mir},
};
use baml_compiler2_hir::{
    contributions::Definition,
    file_package::{file_package, root_relative_path},
    item_data::{
        ClassData, FieldData, MethodOwner, class_data, enum_data, file_classes, file_enums,
        file_functions, file_impls, file_interfaces, file_lets, file_type_aliases, function_data,
        function_llm_meta, impl_block_data, interface_data, is_required_interface_method, let_data,
        let_source_map, method_owner, type_alias_data,
    },
    loc::{ClassLoc, DeclRef, EnumLoc, FunctionLoc, InterfaceLoc, LetLoc, TypeAliasLoc},
    package::{
        DependencyTable, edge_table, is_served_from_interface, lang_roots, owns_no_slot,
        package_functions, package_items, visible_packages,
    },
};
use baml_compiler2_hir_ty::{
    callable::ExternalCallTarget,
    cleanup::{CleanupMethod, cleanup_method},
    extern_loc::{
        AliasRef, ClassRef, EnumRef, ExternFunctionLoc, ExternRowAddr, FunctionRef, GlobalRef,
        ImplIdentity, InterfaceRef, exported_impl_identity, extern_class_method, extern_impl_block,
        extern_impl_method, extern_interface_method, impl_identity, mounted_let_named,
    },
    impls::{ResolvedImplFacts, impl_facts, structural_interface},
    layout,
    lower::qualify_def,
    package_interface::{interface_digest, package_interface},
};
use baml_type::{
    DeclName, WireName,
    wire::{DepSlot, Locator},
};

use crate::{
    MirFunction, MirFunctionId, MirInternalError, OptLevel, RuntimeInterfaceBound, RuntimeLowering,
    bound_sort_key, global_runtime_type, impl_rule, is_model_invoke, lower_function,
    lower_global_initializer, lower_package_init, native_key_for, runtime_signature,
    tir2_to_template,
};

// ============================================================================
// Helpers shared by interner & resolver
// ============================================================================

/// Root-relative display path for `file`, matching `baml_compiler2_emit`'s
/// `relative_source_path` convention.
pub fn relative_source_path(db: &dyn crate::Db, file: SourceFile) -> String {
    let root = file.source_root(db);
    match root.kind(db) {
        SourceRootKind::Workspace | SourceRootKind::Dependency | SourceRootKind::Dynamic => {
            root_relative_path(db, file).display().to_string()
        }
        SourceRootKind::Stdlib => file.path(db).display().to_string(),
    }
}

fn is_builtin_file(db: &dyn crate::Db, file: SourceFile) -> bool {
    file.path(db).to_string_lossy().starts_with("<builtin>/")
}

fn bcu_function_origin(
    is_builtin: bool,
    origin: baml_compiler2_ast::FunctionOrigin,
) -> bcu_mir::FunctionOrigin {
    if is_builtin {
        bcu_mir::FunctionOrigin::Builtin
    } else {
        match origin {
            baml_compiler2_ast::FunctionOrigin::UserDefined => bcu_mir::FunctionOrigin::UserDefined,
            baml_compiler2_ast::FunctionOrigin::Companion => bcu_mir::FunctionOrigin::Companion,
            baml_compiler2_ast::FunctionOrigin::Internal
            | baml_compiler2_ast::FunctionOrigin::TestInitializer => {
                bcu_mir::FunctionOrigin::Internal
            }
            baml_compiler2_ast::FunctionOrigin::AutoDerive => bcu_mir::FunctionOrigin::AutoDerive,
        }
    }
}

fn runtime_fields<'a>(class: &'a ClassData<'_>) -> Vec<(usize, &'a FieldData)> {
    let mut seen = HashSet::new();
    class
        .fields
        .iter()
        .enumerate()
        .filter(|(_, field)| seen.insert(field.name.as_str()))
        .collect()
}

/// Coherence identity of an `implements` block in compiler `DeclName` space,
/// used to align `ImplKey` construction and `BcuResolver` matching.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DeclImplKey {
    interface: DeclName,
    for_ty_pattern: crate::TyTemplate,
    interface_args: Vec<crate::TyTemplate>,
    generic_param_bounds: Vec<Vec<RuntimeInterfaceBound>>,
}

fn decl_impl_key_from_identity(
    db: &dyn crate::Db,
    package: SourceRoot,
    identity: &ImplIdentity,
) -> DeclImplKey {
    let resolved = RuntimeLowering::of(db, package);
    let frame = identity.frame();
    let template = |ty: &baml_type::Ty| tir2_to_template(ty, &resolved, &frame);
    let generic_param_bounds = identity
        .bounds
        .iter()
        .map(|bounds| {
            let mut converted: Vec<RuntimeInterfaceBound> = bounds
                .iter()
                .map(|bound| {
                    let bound = bound.to_plain();
                    RuntimeInterfaceBound {
                        interface: bound.name.clone(),
                        args: bound.generics.iter().map(template).collect(),
                        assoc: bound
                            .associated_types
                            .iter()
                            .map(|(name, ty)| (name.clone(), template(ty)))
                            .collect(),
                    }
                })
                .collect();
            converted.sort_by_cached_key(|bound| bound_sort_key(db, package, bound));
            converted
        })
        .collect();
    DeclImplKey {
        interface: identity.interface.clone(),
        for_ty_pattern: template(&identity.for_ty_pattern.to_plain()),
        interface_args: identity
            .interface_args
            .iter()
            .map(|arg| template(&arg.to_plain()))
            .collect(),
        generic_param_bounds,
    }
}

fn decl_impl_key_for_source_block<'db>(
    db: &'db dyn crate::Db,
    block: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> Option<DeclImplKey> {
    let body_root = file_package(db, block.file(db)).root;
    let facts = impl_facts(db, block).resolved()?;
    let identity = impl_identity(&ResolvedImplFacts::Source { block, facts });
    Some(decl_impl_key_from_identity(db, body_root, &identity))
}

// ============================================================================
// ModuleInterner
// ============================================================================

enum LocalTypeSpec<'db> {
    Class(ClassLoc<'db>, DeclName),
    Enum(EnumLoc<'db>, DeclName),
    Interface(InterfaceLoc<'db>, DeclName),
    RecursiveAlias(TypeAliasLoc<'db>, DeclName),
}

enum LocalFuncSpec<'db> {
    Declared(FunctionLoc<'db>),
    GlobalInit {
        binding: LetLoc<'db>,
        global_id: GlobalId,
    },
    PackageInit,
}

/// Deterministic, local-first symbol interner for lowering one package into a
/// [`BcuModule`].
///
/// Construction (`ModuleInterner::new`) pre-assigns every local `TypeDefId`,
/// `GlobalId`, `FuncId`, and `BcuFileId` before any import is interned,
/// upholding `SymbolTable`'s local-first layout invariant by construction.
pub struct ModuleInterner<'db> {
    db: &'db dyn crate::Db,
    root: SourceRoot,
    deps: DependencyTable,

    // Source files (package files first, plus any foreign files reached by O2
    // cross-package inlining spans).
    files: Vec<String>,
    file_by_id: HashMap<FileId, BcuFileId>,
    known_files: HashMap<FileId, SourceFile>,

    // TypeDefs: locals occupy `0..local_type_specs.len()`, imports follow.
    local_type_specs: Vec<LocalTypeSpec<'db>>,
    local_type_by_head: HashMap<DeclName, TypeDefId>,
    type_import_by_head: HashMap<DeclName, TypeDefId>,
    type_imports: Vec<TypeDefRef>,

    // Globals: locals occupy `0..local_lets.len()`, imports follow.
    local_lets: Vec<(LetLoc<'db>, DeclName)>,
    local_global_by_let: HashMap<LetLoc<'db>, GlobalId>,
    local_global_by_head: HashMap<DeclName, GlobalId>,
    global_import_by_head: HashMap<DeclName, GlobalId>,
    global_imports: Vec<baml_bcu::GlobalRef>,

    // Funcs: locals occupy `0..local_func_specs.len()`, imports follow.
    local_func_specs: Vec<LocalFuncSpec<'db>>,
    local_func_by_loc: HashMap<FunctionLoc<'db>, FuncId>,
    local_init_by_let: HashMap<LetLoc<'db>, FuncId>,
    global_init_order: Vec<(FuncId, GlobalId)>,
    init_func: Option<FuncId>,
    func_import_by_key: HashMap<FuncKey, FuncId>,
    func_imports: Vec<FuncKey>,
}

impl<'db> ModuleInterner<'db> {
    /// Pre-register all local files, nominal type definitions, globals, and
    /// callables of `root` in deterministic order.
    pub fn new(db: &'db dyn crate::Db, root: SourceRoot) -> Self {
        let root_files: Vec<SourceFile> = root.files(db).clone();
        let lowering = RuntimeLowering::of(db, root);

        // 1. Files: own package's files first; also index visible packages'
        //    files so O2 cross-package inlining spans can be interned cleanly.
        let mut files = Vec::with_capacity(root_files.len());
        let mut file_by_id = HashMap::with_capacity(root_files.len());
        let mut known_files = HashMap::new();
        for &file in &root_files {
            let bcu_id = BcuFileId::new(u32::try_from(files.len()).expect("files fit u32"));
            files.push(relative_source_path(db, file));
            file_by_id.insert(file.file_id(db), bcu_id);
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
        let mut local_type_by_head = HashMap::new();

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
                local_type_specs.push(LocalTypeSpec::Interface(iface_loc, head));
            }
        }
        let mut seen_aliases = HashSet::new();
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
                local_type_specs.push(LocalTypeSpec::RecursiveAlias(alias_loc, head));
            }
        }

        // 3. Local globals (`let` / `const`), in file order.
        let mut local_lets = Vec::new();
        let mut local_global_by_let = HashMap::new();
        let mut local_global_by_head = HashMap::new();
        for &file in &root_files {
            for &binding in file_lets(db, file) {
                let head = qualify_def(db, Definition::Let(binding), &let_data(db, binding).name);
                let id = GlobalId::new(u32::try_from(local_lets.len()).expect("globals fit u32"));
                local_global_by_let.insert(binding, id);
                local_global_by_head.insert(head.clone(), id);
                local_lets.push((binding, head));
            }
        }

        // 4. Local functions: slot-owning functions, then global initializers
        //    in dependency order, then `$init` if the package has globals.
        let mut local_func_specs = Vec::new();
        let mut local_func_by_loc = HashMap::new();
        for &func_loc in package_functions(db, root) {
            let id = FuncId::new(u32::try_from(local_func_specs.len()).expect("funcs fit u32"));
            local_func_by_loc.insert(func_loc, id);
            local_func_specs.push(LocalFuncSpec::Declared(func_loc));
        }

        let init_plan = baml_compiler2_hir_ty::globals::package_global_init_plan(db, root);
        let mut local_init_by_let = HashMap::new();
        let mut global_init_order = Vec::with_capacity(init_plan.order.len());
        for &binding in &init_plan.order {
            let global_id = local_global_by_let[&binding];
            let init_fn_id =
                FuncId::new(u32::try_from(local_func_specs.len()).expect("funcs fit u32"));
            local_init_by_let.insert(binding, init_fn_id);
            global_init_order.push((init_fn_id, global_id));
            local_func_specs.push(LocalFuncSpec::GlobalInit { binding, global_id });
        }

        let init_func = if !init_plan.order.is_empty() {
            let id = FuncId::new(u32::try_from(local_func_specs.len()).expect("funcs fit u32"));
            local_func_specs.push(LocalFuncSpec::PackageInit);
            Some(id)
        } else {
            None
        };

        Self {
            db,
            root,
            deps: DependencyTable::new(root),
            files,
            file_by_id,
            known_files,
            local_type_specs,
            local_type_by_head,
            type_import_by_head: HashMap::new(),
            type_imports: Vec::new(),
            local_lets,
            local_global_by_let,
            local_global_by_head,
            global_import_by_head: HashMap::new(),
            global_imports: Vec::new(),
            local_func_specs,
            local_func_by_loc,
            local_init_by_let,
            global_init_order,
            init_func,
            func_import_by_key: HashMap::new(),
            func_imports: Vec::new(),
        }
    }

    /// Intern a [`SourceFile`] into [`BcuFileId`].
    pub fn intern_file(&mut self, file: SourceFile) -> BcuFileId {
        let fid = file.file_id(self.db);
        if let Some(&id) = self.file_by_id.get(&fid) {
            return id;
        }
        let id = BcuFileId::new(u32::try_from(self.files.len()).expect("files fit u32"));
        self.files.push(relative_source_path(self.db, file));
        self.file_by_id.insert(fid, id);
        self.known_files.entry(fid).or_insert(file);
        id
    }

    /// Intern a `baml_base::Span` into a [`BcuSpan`], returning `None` for
    /// sentinel/fake spans.
    pub fn intern_span(&mut self, span: Span) -> Option<BcuSpan> {
        if span.file_id == FileId::sentinel() {
            return None;
        }
        let file = if let Some(&id) = self.file_by_id.get(&span.file_id) {
            id
        } else if let Some(&source_file) = self.known_files.get(&span.file_id) {
            self.intern_file(source_file)
        } else {
            // Fallback across all roots in the database (e.g. a file reached
            // transitively during O2 inlining).
            let found = self
                .db
                .source_roots()
                .roots(self.db)
                .iter()
                .flat_map(|&r| r.files(self.db).iter().copied())
                .find(|&f| f.file_id(self.db) == span.file_id)?;
            self.intern_file(found)
        };
        Some(BcuSpan::new(
            file,
            u32::from(span.range.start()),
            u32::from(span.range.end()),
        ))
    }

    /// Intern an optional `baml_base::Span`.
    pub fn intern_opt_span(&mut self, span: Option<Span>) -> Option<BcuSpan> {
        span.and_then(|s| self.intern_span(s))
    }

    /// Intern a `SourceRoot` into its [`DepSlot`].
    pub fn dep_slot(&mut self, root: SourceRoot) -> DepSlot {
        self.deps.slot(self.db, root)
    }

    /// Intern any nominal type declaration head (`Class`, `Enum`, `Interface`,
    /// or recursive `TypeAlias`) into [`TypeDefId`].
    pub fn intern_type_def(&mut self, head: &DeclName) -> TypeDefId {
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
        self.type_imports.push(TypeDefRef::new(wire));
        self.type_import_by_head.insert(head.clone(), id);
        id
    }

    /// Intern a [`ClassRef`] into [`TypeDefId`].
    pub fn intern_class(&mut self, class: ClassRef<'db>) -> TypeDefId {
        let head = layout::class_head(self.db, class);
        self.intern_type_def(&head)
    }

    /// Intern an [`EnumRef`] into [`TypeDefId`].
    pub fn intern_enum(&mut self, enum_ref: EnumRef<'db>) -> TypeDefId {
        let head = layout::enum_head(self.db, enum_ref);
        self.intern_type_def(&head)
    }

    /// Intern an [`InterfaceRef`] into [`TypeDefId`].
    pub fn intern_interface(&mut self, interface: InterfaceRef<'db>) -> TypeDefId {
        let head = layout::interface_head(self.db, interface);
        self.intern_type_def(&head)
    }

    /// Intern a top-level global (`GlobalRef`) into [`GlobalId`].
    pub fn intern_global(&mut self, global: GlobalRef<'db>) -> GlobalId {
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
                self.intern_global_by_head(&head)
            }
            DeclRef::External(binding) => {
                let head = binding.head(self.db).clone();
                self.intern_global_by_head(&head)
            }
        }
    }

    fn intern_global_by_head(&mut self, head: &DeclName) -> GlobalId {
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
        self.global_imports.push(baml_bcu::GlobalRef::new(wire));
        self.global_import_by_head.insert(head.clone(), id);
        id
    }

    /// Intern a callable ([`FunctionRef`]) into [`FuncId`].
    pub fn intern_func(&mut self, func: FunctionRef<'db>) -> FuncId {
        match func {
            DeclRef::Source(func_loc) => {
                if let Some(&id) = self.local_func_by_loc.get(&func_loc) {
                    return id;
                }
                debug_assert!(
                    file_package(self.db, func_loc.file(self.db)).root != self.root,
                    "local function `{}` was not pre-registered in ModuleInterner",
                    function_data(self.db, func_loc).name
                );
                let key = self.source_func_key(func_loc);
                self.intern_imported_func_key(key)
            }
            DeclRef::External(ext_fn) => {
                let key = self.extern_func_key(ext_fn);
                self.intern_imported_func_key(key)
            }
        }
    }

    /// Intern a global initializer (`LetLoc`) into [`FuncId`].
    pub fn intern_global_init(&mut self, binding: LetLoc<'db>) -> FuncId {
        if let Some(&id) = self.local_init_by_let.get(&binding) {
            return id;
        }
        let global_id = self.intern_global(DeclRef::Source(binding));
        self.intern_imported_func_key(FuncKey::GlobalInit(global_id))
    }

    fn intern_imported_func_key(&mut self, key: FuncKey) -> FuncId {
        if let Some(&id) = self.func_import_by_key.get(&key) {
            return id;
        }
        let raw = u32::try_from(self.local_func_specs.len() + self.func_imports.len())
            .expect("funcs fit u32");
        let id = FuncId::new(raw);
        self.func_imports.push(key.clone());
        self.func_import_by_key.insert(key, id);
        id
    }

    fn source_func_key(&mut self, func_loc: FunctionLoc<'db>) -> FuncKey {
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
                .map(|bounds| bounds.iter().map(|b| self.intern_bound(b)).collect())
                .collect(),
        }
    }

    // ── Type conversion helpers ─────────────────────────────────────────────

    pub fn intern_runtime_ty(&mut self, ty: &crate::RuntimeTy) -> bcu_mir::RuntimeTy {
        ty.map_heads(&mut |decl: &DeclName| self.intern_type_def(decl))
    }

    pub fn intern_realized_ty(&mut self, ty: &crate::RealizedTy) -> bcu_mir::RealizedTy {
        ty.map_heads(&mut |decl: &DeclName| self.intern_type_def(decl))
    }

    pub fn intern_template(&mut self, ty: &crate::TyTemplate) -> bcu_mir::TyTemplate {
        ty.map_heads(&mut |decl: &DeclName| self.intern_type_def(decl))
    }

    pub fn intern_template_interface(
        &mut self,
        iface: &crate::TyTemplateInterface,
    ) -> bcu_mir::TyTemplateInterface {
        iface.map_heads(&mut |decl: &DeclName| self.intern_type_def(decl))
    }

    pub fn intern_runtime_interface(
        &mut self,
        iface: &baml_type::RuntimeInterface<DeclName>,
    ) -> bcu_mir::RuntimeInterface {
        iface.map_heads(&mut |decl: &DeclName| self.intern_type_def(decl))
    }

    pub fn intern_bound(
        &mut self,
        bound: &RuntimeInterfaceBound,
    ) -> bcu_mir::RuntimeInterfaceBound {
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

    pub fn intern_signature(&mut self, sig: &crate::RuntimeSignature) -> bcu_mir::RuntimeSignature {
        bcu_mir::RuntimeSignature {
            param_names: sig.param_names.clone(),
            param_types: sig
                .param_types
                .iter()
                .map(|t| self.intern_template(t))
                .collect(),
            param_has_default: sig.param_has_default.clone(),
            return_type: self.intern_template(&sig.return_type),
            throws_type: self.intern_template(&sig.throws_type),
            docstring: sig.docstring.clone(),
            display_type_params: sig.display_type_params.clone(),
            type_param_names: sig.type_param_names.clone(),
            generic_param_bounds: sig
                .generic_param_bounds
                .iter()
                .map(|bounds| bounds.iter().map(|b| self.intern_bound(b)).collect())
                .collect(),
            display_param_types: sig.display_param_types.clone(),
            display_return_type: sig.display_return_type.clone(),
        }
    }

    // ── Local declaration builders ──────────────────────────────────────────

    fn build_local_class_decl(
        &mut self,
        class_loc: ClassLoc<'db>,
        lowering: &RuntimeLowering<'_>,
    ) -> LocalClassDecl {
        let db = self.db;
        let class = class_data(db, class_loc);
        let class_generic_params = baml_compiler2_hir_ty::lower::class_generic_frame(db, class_loc);
        let fields_data = runtime_fields(class);
        let resolved_fields = baml_compiler2_hir_ty::lower::resolve_class_fields(db, class_loc);
        debug_assert_eq!(resolved_fields.len(), class.fields.len());

        let fields = fields_data
            .iter()
            .map(|&(index, field)| {
                let (_, tir_ty, _) = &resolved_fields[index];
                let field_ty = lowering.convert(tir_ty);
                let field_template = tir2_to_template(tir_ty, lowering, &class_generic_params);
                LocalClassField {
                    name: field.name.clone(),
                    ty: self.intern_runtime_ty(&field_ty),
                    template: self.intern_template(&field_template),
                    description: field.attrs.schema.description.clone(),
                    alias: field.attrs.schema.alias.clone(),
                    docstring: field.docstring.clone(),
                    skip: field.attrs.skip,
                    stream_done: field.attrs.stream_done,
                    must_exist: field.attrs.must_exist,
                    json_rename: field.attrs.json_rename.clone(),
                    json_flatten: field.attrs.json_flatten,
                    json_fallback: field.attrs.json_fallback,
                    json_omit_null: class.attrs.json_omit_nulls
                        && baml_compiler2_hir_ty::json_attrs::is_optional(db, tir_ty),
                    redact: field.attrs.redact,
                }
            })
            .collect();

        let mut methods = Vec::new();
        let mut cleanup = None;
        for &method in &class.methods {
            if owns_no_slot(db, method) {
                debug_assert!(
                    cleanup_method(db, method) != Some(CleanupMethod::Finalizer),
                    "a class's finalizer owns a slot"
                );
                continue;
            }
            let func_id = self.intern_func(DeclRef::Source(method));
            methods.push((function_data(db, method).name.clone(), func_id));
            if cleanup_method(db, method) == Some(CleanupMethod::Finalizer) {
                debug_assert!(cleanup.is_none(), "a class has at most one finalizer");
                cleanup = Some(func_id);
            }
        }

        LocalClassDecl {
            fields,
            description: class.attrs.schema.description.clone(),
            alias: class.attrs.schema.alias.clone(),
            docstring: class.docstring.clone(),
            stream_done: class.attrs.stream_done,
            redact: class.attrs.redact,
            declared_crossing: layout::class_crossing(db, DeclRef::Source(class_loc)),
            media: layout::class_media(db, DeclRef::Source(class_loc)),
            generic_param_count: u32::try_from(class.generic_params.len())
                .expect("generic_param_count fits u32"),
            methods,
            cleanup,
        }
    }

    fn build_local_enum_decl(&self, enum_loc: EnumLoc<'db>) -> LocalEnumDecl {
        let enm = enum_data(self.db, enum_loc);
        let variants = enm
            .variants
            .iter()
            .map(|variant| LocalEnumVariant {
                name: variant.name.clone(),
                description: variant.attrs.schema.description.clone(),
                alias: variant.attrs.schema.alias.clone(),
                docstring: variant.docstring.clone(),
                skip: variant.attrs.skip,
                json_rename: variant.attrs.json_rename.clone(),
            })
            .collect();
        LocalEnumDecl {
            variants,
            description: enm.attrs.schema.description.clone(),
            alias: enm.attrs.schema.alias.clone(),
            docstring: enm.docstring.clone(),
        }
    }

    fn build_local_interface_decl(
        &mut self,
        iface_loc: InterfaceLoc<'db>,
        head: &DeclName,
        lowering: &RuntimeLowering<'_>,
    ) -> LocalInterfaceDecl {
        let db = self.db;
        let interface = interface_data(db, iface_loc);

        let to_runtime = |ty: &baml_type::Ty| -> crate::RuntimeTy {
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

        let assoc_decl: Vec<(Name, baml_type::RuntimeInterface<DeclName>)> = interface
            .associated_types
            .iter()
            .filter_map(|at| {
                baml_compiler2_hir_ty::lower::interface_assoc_bound(db, iface_loc, at.name.clone())
                    .0
                    .as_ref()
                    .and_then(baml_type::Ty::as_interface)
                    .map(|bound| (at.name.clone(), to_runtime_interface(&bound)))
            })
            .collect();

        let fields_decl: Vec<(Name, crate::RuntimeTy, Option<String>)> =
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

        let structural_default = structural_interface(db, head).map(|kind| {
            let native = baml_compiler2_hir_ty::callable::lang_function(
                db,
                baml_base::LangPackage::Baml,
                &[],
                kind.native_function(),
            )
            .expect("a structural interface has its native implementation");
            let func_id = self.intern_func(native);
            (kind, func_id)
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
            .map(|(name, b)| (name, self.intern_runtime_interface(&b)))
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
            structural_default,
        }
    }

    fn build_local_alias_decl(
        &mut self,
        head: &DeclName,
        lowering: &RuntimeLowering<'_>,
    ) -> Result<bcu_mir::RealizedTy, MirInternalError> {
        let value = lowering.convert(&lowering.aliases.aliases[head]);
        let definition = crate::RealizedTy::try_from(&value).map_err(|e| MirInternalError {
            message: format!(
                "type alias `{}` lowered to a non-realized type (`{}`)",
                lowering.wire(head).render_dotted(false),
                e.variant,
            ),
            span: None,
        })?;
        Ok(self.intern_realized_ty(&definition))
    }

    // ── MIR conversion helpers ──────────────────────────────────────────────

    fn convert_mir_function(
        &mut self,
        mir: &MirFunction<'db>,
        meta: MirFuncMeta,
    ) -> bcu_mir::MirFunction {
        let span = self.intern_opt_span(mir.span);
        let mut inline_scopes = Vec::new();
        let mut inline_scope_map: HashMap<*const crate::InlineScope<'db>, bcu_mir::InlineScopeId> =
            HashMap::new();

        let kind = match &mir.kind {
            crate::MirFunctionKind::Bytecode(body) => {
                let bcu_body = self.convert_body(body, &mut inline_scopes, &mut inline_scope_map);
                bcu_mir::MirFunctionKind::Bytecode(bcu_body)
            }
            crate::MirFunctionKind::Builtin(builtin_kind) => bcu_mir::MirFunctionKind::Builtin {
                kind: *builtin_kind,
                native_key: meta.native_key,
            },
        };

        let lambdas = mir
            .lambdas
            .iter()
            .map(|lambda| {
                let synth = match &lambda.identity {
                    MirFunctionId::Synthetic { kind, ordinal, .. } => Some((
                        convert_synthetic_kind(*kind),
                        u32::try_from(*ordinal).expect("synthetic ordinal fits u32"),
                    )),
                    _ => None,
                };
                let lambda_sig = lambda
                    .signature
                    .as_ref()
                    .map(|sig| self.intern_signature(sig));
                self.convert_mir_function(
                    lambda,
                    MirFuncMeta {
                        signature: lambda_sig,
                        origin: bcu_mir::FunctionOrigin::Internal,
                        body_meta: None,
                        trace_passthrough: false,
                        native_key: None,
                        loop_form: None,
                        synthetic: synth,
                    },
                )
            })
            .collect();

        bcu_mir::MirFunction {
            arity: mir.arity,
            span,
            kind,
            lambdas,
            synthetic: meta.synthetic,
            layout: mir.layout.clone(),
            signature: meta.signature,
            origin: meta.origin,
            body_meta: meta.body_meta,
            trace_passthrough: meta.trace_passthrough,
            loop_form: meta.loop_form,
            inline_scopes,
        }
    }

    fn convert_body(
        &mut self,
        body: &crate::MirFunctionBody<'db>,
        inline_scopes: &mut Vec<bcu_mir::InlineScope>,
        inline_scope_map: &mut HashMap<*const crate::InlineScope<'db>, bcu_mir::InlineScopeId>,
    ) -> bcu_mir::MirFunctionBody {
        let locals = body
            .locals
            .iter()
            .map(|local| bcu_mir::LocalDecl {
                name: local.name.clone(),
                ty: self.intern_runtime_ty(&local.ty),
                span: self.intern_opt_span(local.span),
                scope_span: self.intern_opt_span(local.scope_span),
                is_captured: local.is_captured,
                maybe_omitted: local.maybe_omitted,
                checked_unknown: local.checked_unknown,
            })
            .collect();

        let captures = body
            .captures
            .iter()
            .map(|opt_ty| opt_ty.as_ref().map(|ty| self.intern_runtime_ty(ty)))
            .collect();

        let blocks = body
            .blocks
            .iter()
            .map(|block| self.convert_block(block, inline_scopes, inline_scope_map))
            .collect();

        bcu_mir::MirFunctionBody {
            blocks,
            entry: convert_block_id(body.entry),
            locals,
            captures,
        }
    }

    fn convert_block(
        &mut self,
        block: &crate::BasicBlock<'db>,
        inline_scopes: &mut Vec<bcu_mir::InlineScope>,
        inline_scope_map: &mut HashMap<*const crate::InlineScope<'db>, bcu_mir::InlineScopeId>,
    ) -> bcu_mir::BasicBlock {
        let statements = block
            .statements
            .iter()
            .map(|stmt| bcu_mir::Statement {
                kind: self.convert_statement_kind(&stmt.kind),
                span: self.intern_opt_span(stmt.span),
            })
            .collect();

        let terminator = block
            .terminator
            .as_ref()
            .map(|term| self.convert_terminator(term));

        let inline = block
            .inline
            .as_ref()
            .map(|scope| self.intern_inline_scope(scope, inline_scopes, inline_scope_map));

        bcu_mir::BasicBlock {
            id: convert_block_id(block.id),
            statements,
            terminator,
            span: self.intern_opt_span(block.span),
            terminator_span: self.intern_opt_span(block.terminator_span),
            unwind: block.unwind.map(convert_block_id),
            handling: block.handling.map(convert_block_id),
            landing: block.landing.map(|l| bcu_mir::Landing {
                error_local: convert_local(l.error_local),
                context_local: convert_local(l.context_local),
            }),
            shielded: block.shielded,
            inline,
        }
    }

    fn intern_inline_scope(
        &mut self,
        scope: &Arc<crate::InlineScope<'db>>,
        inline_scopes: &mut Vec<bcu_mir::InlineScope>,
        inline_scope_map: &mut HashMap<*const crate::InlineScope<'db>, bcu_mir::InlineScopeId>,
    ) -> bcu_mir::InlineScopeId {
        let ptr = Arc::as_ptr(scope);
        if let Some(&id) = inline_scope_map.get(&ptr) {
            return id;
        }
        let parent = scope
            .parent
            .as_ref()
            .map(|p| self.intern_inline_scope(p, inline_scopes, inline_scope_map));
        let callee = self.convert_inline_callee(&scope.callee);
        let call_span = self.intern_opt_span(scope.call_span);
        let id = bcu_mir::InlineScopeId::new(
            u32::try_from(inline_scopes.len()).expect("inline_scopes fit u32"),
        );
        inline_scopes.push(bcu_mir::InlineScope {
            callee,
            call_span,
            parent,
            native: scope.native,
        });
        inline_scope_map.insert(ptr, id);
        id
    }

    fn convert_inline_callee(&mut self, id: &MirFunctionId<'db>) -> bcu_mir::InlineCallee {
        match id {
            MirFunctionId::Declared(func_loc) => {
                bcu_mir::InlineCallee::Func(self.intern_func(DeclRef::Source(*func_loc)))
            }
            MirFunctionId::Initializer(binding) => {
                bcu_mir::InlineCallee::Func(self.intern_global_init(*binding))
            }
            MirFunctionId::PackageInit(root) => {
                if *root == self.root
                    && let Some(init_id) = self.init_func
                {
                    return bcu_mir::InlineCallee::Func(init_id);
                }
                // A foreign `$init` is never inlined, so reaching here is unexpected.
                unreachable!("unexpected foreign PackageInit in InlineScope")
            }
            MirFunctionId::Synthetic {
                parent,
                kind,
                ordinal,
            } => {
                let parent_callee = match parent.as_ref() {
                    crate::FunctionOwner::Function(func_loc) => {
                        bcu_mir::InlineCallee::Func(self.intern_func(DeclRef::Source(*func_loc)))
                    }
                    crate::FunctionOwner::Let(binding) => {
                        bcu_mir::InlineCallee::Func(self.intern_global_init(*binding))
                    }
                    crate::FunctionOwner::PackageInit(root) => {
                        self.convert_inline_callee(&MirFunctionId::PackageInit(*root))
                    }
                    crate::FunctionOwner::Synthetic(inner) => self.convert_inline_callee(inner),
                };
                bcu_mir::InlineCallee::Synthetic {
                    parent: Box::new(parent_callee),
                    kind: convert_synthetic_kind(*kind),
                    ordinal: u32::try_from(*ordinal).expect("synthetic ordinal fits u32"),
                }
            }
        }
    }

    fn convert_statement_kind(
        &mut self,
        kind: &crate::StatementKind<'db>,
    ) -> bcu_mir::StatementKind {
        match kind {
            crate::StatementKind::Assign { destination, value } => bcu_mir::StatementKind::Assign {
                destination: convert_place(destination),
                value: self.convert_rvalue(value),
            },
            crate::StatementKind::Drop(place) => bcu_mir::StatementKind::Drop(convert_place(place)),
            crate::StatementKind::FreshCell { local, carry_value } => {
                bcu_mir::StatementKind::FreshCell {
                    local: convert_local(*local),
                    carry_value: *carry_value,
                }
            }
            crate::StatementKind::Intrinsic { op, args } => bcu_mir::StatementKind::Intrinsic {
                op: convert_intrinsic_op(*op),
                args: args.iter().map(|a| self.convert_operand(a)).collect(),
            },
            crate::StatementKind::VirtualFieldStore {
                iface,
                receiver,
                field_index,
                field,
                value,
            } => bcu_mir::StatementKind::VirtualFieldStore {
                iface: self.intern_template_interface(iface),
                receiver: self.convert_operand(receiver),
                field_index: *field_index,
                field: field.clone(),
                value: self.convert_operand(value),
            },
            crate::StatementKind::StoreGlobal { global, value } => {
                bcu_mir::StatementKind::StoreGlobal {
                    global: self.intern_global(*global),
                    value: self.convert_operand(value),
                }
            }
            crate::StatementKind::Nop => bcu_mir::StatementKind::Nop,
        }
    }

    fn convert_terminator(&mut self, term: &crate::Terminator<'db>) -> bcu_mir::Terminator {
        match term {
            crate::Terminator::Goto { target } => bcu_mir::Terminator::Goto {
                target: convert_block_id(*target),
            },
            crate::Terminator::Branch {
                condition,
                then_block,
                else_block,
            } => bcu_mir::Terminator::Branch {
                condition: self.convert_operand(condition),
                then_block: convert_block_id(*then_block),
                else_block: convert_block_id(*else_block),
            },
            crate::Terminator::NarrowBind {
                source,
                test,
                destination,
                then_block,
                else_block,
            } => bcu_mir::Terminator::NarrowBind {
                source: self.convert_operand(source),
                test: self.convert_type_test(test),
                destination: convert_local(*destination),
                then_block: convert_block_id(*then_block),
                else_block: convert_block_id(*else_block),
            },
            crate::Terminator::Switch {
                discriminant,
                arms,
                otherwise,
                exhaustive,
                arm_names,
            } => bcu_mir::Terminator::Switch {
                discriminant: self.convert_operand(discriminant),
                arms: arms
                    .iter()
                    .map(|&(key, target)| (self.convert_switch_key(key), convert_block_id(target)))
                    .collect(),
                otherwise: convert_block_id(*otherwise),
                exhaustive: *exhaustive,
                arm_names: arm_names
                    .iter()
                    .map(|(key, name)| (self.convert_switch_key(*key), name.clone()))
                    .collect(),
            },
            crate::Terminator::Return => bcu_mir::Terminator::Return,
            crate::Terminator::Call {
                has_trace,
                callee,
                args,
                ntypeargs,
                destination,
                target,
                unwind,
            } => bcu_mir::Terminator::Call {
                has_trace: *has_trace,
                callee: self.convert_operand(callee),
                args: args.iter().map(|a| self.convert_operand(a)).collect(),
                ntypeargs: *ntypeargs,
                destination: convert_place(destination),
                target: convert_block_id(*target),
                unwind: unwind.map(convert_block_id),
            },
            crate::Terminator::CallValue {
                has_trace,
                layout,
                callee,
                args,
                destination,
                target,
                unwind,
            } => bcu_mir::Terminator::CallValue {
                has_trace: *has_trace,
                layout: layout.clone(),
                callee: self.convert_operand(callee),
                args: args.iter().map(|a| self.convert_operand(a)).collect(),
                destination: convert_place(destination),
                target: convert_block_id(*target),
                unwind: unwind.map(convert_block_id),
            },
            crate::Terminator::VirtualCall {
                has_trace,
                layout,
                iface,
                method,
                args,
                ntypeargs,
                self_arg,
                destination,
                target,
                unwind,
            } => bcu_mir::Terminator::VirtualCall {
                has_trace: *has_trace,
                layout: layout.clone(),
                iface: self.intern_template_interface(iface),
                method: method.clone(),
                args: args.iter().map(|a| self.convert_operand(a)).collect(),
                ntypeargs: *ntypeargs,
                self_arg: *self_arg,
                destination: convert_place(destination),
                target: convert_block_id(*target),
                unwind: unwind.map(convert_block_id),
            },
            crate::Terminator::Unreachable => bcu_mir::Terminator::Unreachable,
            crate::Terminator::Spawn {
                plan,
                future,
                resume,
            } => bcu_mir::Terminator::Spawn {
                plan: self.convert_operand(plan),
                future: convert_place(future),
                resume: convert_block_id(*resume),
            },
            crate::Terminator::Await {
                future,
                destination,
                target,
                unwind,
            } => bcu_mir::Terminator::Await {
                future: convert_place(future),
                destination: convert_place(destination),
                target: convert_block_id(*target),
                unwind: unwind.map(convert_block_id),
            },
            crate::Terminator::AwaitAny {
                futures,
                destination,
                target,
                unwind,
            } => bcu_mir::Terminator::AwaitAny {
                futures: self.convert_operand(futures),
                destination: convert_place(destination),
                target: convert_block_id(*target),
                unwind: unwind.map(convert_block_id),
            },
            crate::Terminator::Throw { value } => bcu_mir::Terminator::Throw {
                value: self.convert_operand(value),
            },
            crate::Terminator::Rethrow { value, context } => bcu_mir::Terminator::Rethrow {
                value: self.convert_operand(value),
                context: self.convert_operand(context),
            },
        }
    }

    fn convert_rvalue(&mut self, rvalue: &crate::Rvalue<'db>) -> bcu_mir::Rvalue {
        match rvalue {
            crate::Rvalue::TraceHookSettings { with_settings } => {
                bcu_mir::Rvalue::TraceHookSettings {
                    with_settings: *with_settings,
                }
            }
            crate::Rvalue::Use(op) => bcu_mir::Rvalue::Use(self.convert_operand(op)),
            crate::Rvalue::Narrow(op) => bcu_mir::Rvalue::Narrow(self.convert_operand(op)),
            crate::Rvalue::Widen(op) => bcu_mir::Rvalue::Widen(self.convert_operand(op)),
            crate::Rvalue::IsOmitted(place) => bcu_mir::Rvalue::IsOmitted(convert_place(place)),
            crate::Rvalue::Take(place) => bcu_mir::Rvalue::Take(convert_place(place)),
            crate::Rvalue::BinaryOp {
                op,
                kind,
                left,
                right,
            } => bcu_mir::Rvalue::BinaryOp {
                op: convert_bin_op(*op),
                kind: convert_operand_kind(*kind),
                left: self.convert_operand(left),
                right: self.convert_operand(right),
            },
            crate::Rvalue::UnaryOp { op, operand } => bcu_mir::Rvalue::UnaryOp {
                op: convert_unary_op(*op),
                operand: self.convert_operand(operand),
            },
            crate::Rvalue::Convert { from, to, operand } => bcu_mir::Rvalue::Convert {
                from: convert_operand_kind(*from),
                to: convert_operand_kind(*to),
                operand: self.convert_operand(operand),
            },
            crate::Rvalue::ConcatStrings(parts) => bcu_mir::Rvalue::ConcatStrings(
                parts.iter().map(|p| self.convert_operand(p)).collect(),
            ),
            crate::Rvalue::Array(elem_ty, elems) => bcu_mir::Rvalue::Array(
                self.intern_template(elem_ty),
                elems.iter().map(|e| self.convert_operand(e)).collect(),
            ),
            crate::Rvalue::Uint8Array(bytes) => bcu_mir::Rvalue::Uint8Array(bytes.clone()),
            crate::Rvalue::Map(key_ty, val_ty, entries) => bcu_mir::Rvalue::Map(
                self.intern_template(key_ty),
                self.intern_template(val_ty),
                entries
                    .iter()
                    .map(|(k, v)| (self.convert_operand(k), self.convert_operand(v)))
                    .collect(),
            ),
            crate::Rvalue::Aggregate { kind, fields } => bcu_mir::Rvalue::Aggregate {
                kind: self.convert_aggregate_kind(kind),
                fields: fields.iter().map(|f| self.convert_operand(f)).collect(),
            },
            crate::Rvalue::Discriminant(place) => {
                bcu_mir::Rvalue::Discriminant(convert_place(place))
            }
            crate::Rvalue::TypeTag(place) => bcu_mir::Rvalue::TypeTag(convert_place(place)),
            crate::Rvalue::Len(place) => bcu_mir::Rvalue::Len(convert_place(place)),
            crate::Rvalue::IsType { operand, test } => bcu_mir::Rvalue::IsType {
                operand: self.convert_operand(operand),
                test: self.convert_type_test(test),
            },
            crate::Rvalue::IsTypeTag { operand, tag } => bcu_mir::Rvalue::IsTypeTag {
                operand: self.convert_operand(operand),
                tag: *tag,
            },
            crate::Rvalue::SatisfiesBound { ty, bound } => bcu_mir::Rvalue::SatisfiesBound {
                ty: self.convert_operand(ty),
                bound: self.intern_template_interface(bound),
            },
            crate::Rvalue::MakeClosure {
                lambda_idx,
                captures,
                type_arg_templates,
            } => bcu_mir::Rvalue::MakeClosure {
                lambda_idx: *lambda_idx,
                captures: captures.iter().map(|c| self.convert_operand(c)).collect(),
                type_arg_templates: type_arg_templates
                    .iter()
                    .map(|t| self.intern_template(t))
                    .collect(),
            },
            crate::Rvalue::MakeBoundMethod {
                func,
                receiver,
                frame,
            } => bcu_mir::Rvalue::MakeBoundMethod {
                func: self.intern_func(*func),
                receiver: self.convert_operand(receiver),
                frame: match frame {
                    crate::BoundFrame::Receiver => bcu_mir::BoundFrame::Receiver,
                    crate::BoundFrame::Explicit(templates) => bcu_mir::BoundFrame::Explicit(
                        templates.iter().map(|t| self.intern_template(t)).collect(),
                    ),
                },
            },
            crate::Rvalue::MakeVirtualBoundMethod {
                iface,
                method,
                receiver,
                type_args,
            } => bcu_mir::Rvalue::MakeVirtualBoundMethod {
                iface: self.intern_template_interface(iface),
                method: method.clone(),
                receiver: self.convert_operand(receiver),
                type_args: type_args.iter().map(|t| self.intern_template(t)).collect(),
            },
            crate::Rvalue::MakeVirtualFunction {
                self_ty,
                iface,
                method,
                type_args,
            } => bcu_mir::Rvalue::MakeVirtualFunction {
                self_ty: self.intern_template(self_ty),
                iface: self.intern_template_interface(iface),
                method: method.clone(),
                type_args: type_args.iter().map(|a| self.convert_operand(a)).collect(),
            },
            crate::Rvalue::VirtualFieldAccess {
                iface,
                receiver,
                field_index,
                field,
            } => bcu_mir::Rvalue::VirtualFieldAccess {
                iface: self.intern_template_interface(iface),
                receiver: self.convert_operand(receiver),
                field_index: *field_index,
                field: field.clone(),
            },
            crate::Rvalue::MakeGenericFunction {
                func,
                type_arg_templates,
            } => bcu_mir::Rvalue::MakeGenericFunction {
                func: self.intern_func(*func),
                type_arg_templates: type_arg_templates
                    .iter()
                    .map(|t| self.intern_template(t))
                    .collect(),
            },
            crate::Rvalue::MakeGenericFunctionFromValue {
                value,
                type_arg_templates,
            } => bcu_mir::Rvalue::MakeGenericFunctionFromValue {
                value: self.convert_operand(value),
                type_arg_templates: type_arg_templates
                    .iter()
                    .map(|t| self.intern_template(t))
                    .collect(),
            },
            crate::Rvalue::LoadType(template) => {
                bcu_mir::Rvalue::LoadType(self.intern_template(template))
            }
            crate::Rvalue::CurrentPackage => bcu_mir::Rvalue::CurrentPackage,
        }
    }

    fn convert_aggregate_kind(
        &mut self,
        kind: &crate::AggregateKind<'db>,
    ) -> bcu_mir::AggregateKind {
        match kind {
            crate::AggregateKind::Array => bcu_mir::AggregateKind::Array,
            crate::AggregateKind::Class {
                class,
                type_arg_templates,
                finalizable,
            } => bcu_mir::AggregateKind::Class {
                class: self.intern_class(*class),
                type_arg_templates: type_arg_templates
                    .iter()
                    .map(|t| self.intern_template(t))
                    .collect(),
                finalizable: *finalizable,
            },
            crate::AggregateKind::Tuple { element_templates } => bcu_mir::AggregateKind::Tuple {
                element_templates: element_templates
                    .iter()
                    .map(|t| self.intern_template(t))
                    .collect(),
            },
        }
    }

    fn convert_operand(&mut self, operand: &crate::Operand<'db>) -> bcu_mir::Operand {
        match operand {
            crate::Operand::Copy(place) => bcu_mir::Operand::Copy(convert_place(place)),
            crate::Operand::Move(place) => bcu_mir::Operand::Move(convert_place(place)),
            crate::Operand::Constant(constant) => {
                bcu_mir::Operand::Constant(self.convert_constant(constant))
            }
        }
    }

    fn convert_constant(&mut self, constant: &crate::Constant<'db>) -> bcu_mir::Constant {
        match constant {
            crate::Constant::Int(v) => bcu_mir::Constant::Int(*v),
            crate::Constant::Bigint(v) => bcu_mir::Constant::Bigint(v.clone()),
            crate::Constant::Float(v) => bcu_mir::Constant::Float(*v),
            crate::Constant::String(v) => bcu_mir::Constant::String(v.clone()),
            crate::Constant::Bool(v) => bcu_mir::Constant::Bool(*v),
            crate::Constant::Null => bcu_mir::Constant::Null,
            crate::Constant::OmittedArg => bcu_mir::Constant::OmittedArg,
            crate::Constant::Function(func_ref) => {
                bcu_mir::Constant::Function(self.intern_func(*func_ref))
            }
            crate::Constant::GlobalItem(global_ref) => {
                bcu_mir::Constant::GlobalItem(self.intern_global(*global_ref))
            }
            crate::Constant::GlobalInitializer(binding) => {
                bcu_mir::Constant::GlobalInitializer(self.intern_global_init(*binding))
            }
            crate::Constant::GenericFunction { func, type_args } => {
                bcu_mir::Constant::GenericFunction {
                    func: self.intern_func(*func),
                    type_args: type_args
                        .iter()
                        .map(|t| self.intern_realized_ty(t))
                        .collect(),
                }
            }
            crate::Constant::EnumVariant { enum_ref, index } => bcu_mir::Constant::EnumVariant {
                enum_ref: self.intern_enum(*enum_ref),
                index: *index,
            },
        }
    }

    fn convert_switch_key(&mut self, key: crate::SwitchKey<'db>) -> bcu_mir::SwitchKey {
        match key {
            crate::SwitchKey::Int(v) => bcu_mir::SwitchKey::Int(v),
            crate::SwitchKey::Class(class) => bcu_mir::SwitchKey::Class(self.intern_class(class)),
        }
    }

    fn convert_type_test(&mut self, test: &crate::TypeTest<'db>) -> bcu_mir::TypeTest {
        match test {
            crate::TypeTest::Class { class, args } => bcu_mir::TypeTest::Class {
                class: self.intern_class(*class),
                args: args.iter().map(|t| self.intern_template(t)).collect(),
            },
            crate::TypeTest::Enum(enum_ref) => bcu_mir::TypeTest::Enum(self.intern_enum(*enum_ref)),
            crate::TypeTest::Template(template) => {
                bcu_mir::TypeTest::Template(self.intern_template(template))
            }
        }
    }

    fn convert_impl_rule(&mut self, rule: &crate::ImplRule<'db>) -> bcu_mir::ImplRule {
        let db = self.db;
        let interface = self.intern_interface(rule.interface);
        let for_ty_pattern = self.intern_template(&rule.for_ty_pattern);
        let generic_param_bounds = rule
            .generic_param_bounds
            .iter()
            .map(|bounds| bounds.iter().map(|b| self.intern_bound(b)).collect())
            .collect();
        let interface_args = rule
            .interface_args
            .iter()
            .map(|arg| self.intern_template(arg))
            .collect();
        let interface_assoc = rule
            .interface_assoc
            .iter()
            .map(|(name, ty)| (name.clone(), self.intern_template(ty)))
            .collect();
        let methods = rule
            .methods
            .iter()
            .filter(|(_, method)| !owns_no_slot(db, *method))
            .map(|(name, method)| (name.clone(), self.intern_func(DeclRef::Source(*method))))
            .collect();
        bcu_mir::ImplRule {
            interface,
            for_ty_pattern,
            generic_param_bounds,
            interface_args,
            interface_assoc,
            generic_arity: rule.generic_arity,
            methods,
            field_links: rule.field_links.clone(),
        }
    }
}

// ── Leaf type conversions (old MIR -> baml_bcu::mir) ────────────────────────

fn convert_block_id(id: crate::BlockId) -> bcu_mir::BlockId {
    bcu_mir::BlockId(id.0)
}

fn convert_local(local: crate::Local) -> bcu_mir::Local {
    bcu_mir::Local(local.0)
}

fn convert_synthetic_kind(kind: crate::SyntheticKind) -> bcu_mir::SyntheticKind {
    match kind {
        crate::SyntheticKind::Lambda => bcu_mir::SyntheticKind::Lambda,
        crate::SyntheticKind::Tagged => bcu_mir::SyntheticKind::Tagged,
    }
}

fn convert_index_kind(kind: crate::IndexKind) -> bcu_mir::IndexKind {
    match kind {
        crate::IndexKind::Array => bcu_mir::IndexKind::Array,
        crate::IndexKind::Map => bcu_mir::IndexKind::Map,
        crate::IndexKind::Tuple => bcu_mir::IndexKind::Tuple,
    }
}

fn convert_cell_id(cell: crate::CellId) -> bcu_mir::CellId {
    match cell {
        crate::CellId::Local(l) => bcu_mir::CellId::Local(convert_local(l)),
        crate::CellId::Capture(idx) => bcu_mir::CellId::Capture(idx),
    }
}

fn convert_place(place: &crate::Place) -> bcu_mir::Place {
    match place {
        crate::Place::Local(l) => bcu_mir::Place::Local(convert_local(*l)),
        crate::Place::Field { base, field } => bcu_mir::Place::Field {
            base: Box::new(convert_place(base)),
            field: *field,
        },
        crate::Place::Index { base, index, kind } => bcu_mir::Place::Index {
            base: Box::new(convert_place(base)),
            index: convert_local(*index),
            kind: convert_index_kind(*kind),
        },
        crate::Place::Capture(idx) => bcu_mir::Place::Capture(*idx),
        crate::Place::Deref(cell) => bcu_mir::Place::Deref(convert_cell_id(*cell)),
    }
}

fn convert_intrinsic_op(op: crate::IntrinsicOp) -> bcu_mir::IntrinsicOp {
    match op {
        crate::IntrinsicOp::Log(level) => bcu_mir::IntrinsicOp::Log(match level {
            crate::LogLevel::Info => bcu_mir::LogLevel::Info,
            crate::LogLevel::Debug => bcu_mir::LogLevel::Debug,
            crate::LogLevel::Warn => bcu_mir::LogLevel::Warn,
            crate::LogLevel::Error => bcu_mir::LogLevel::Error,
        }),
        crate::IntrinsicOp::BindType(slot) => bcu_mir::IntrinsicOp::BindType(slot),
        crate::IntrinsicOp::ApplyTraceHook => bcu_mir::IntrinsicOp::ApplyTraceHook,
        crate::IntrinsicOp::BuiltinTraceHook(hook) => {
            bcu_mir::IntrinsicOp::BuiltinTraceHook(match hook {
                crate::BuiltinTraceHook::Hidden => bcu_mir::BuiltinTraceHook::Hidden,
                crate::BuiltinTraceHook::Timing => bcu_mir::BuiltinTraceHook::Timing,
                crate::BuiltinTraceHook::Span => bcu_mir::BuiltinTraceHook::Span,
                crate::BuiltinTraceHook::Rich => bcu_mir::BuiltinTraceHook::Rich,
                crate::BuiltinTraceHook::EmptySpan => bcu_mir::BuiltinTraceHook::EmptySpan,
            })
        }
    }
}

fn convert_operand_kind(kind: crate::OperandKind) -> bcu_mir::OperandKind {
    match kind {
        crate::OperandKind::Int => bcu_mir::OperandKind::Int,
        crate::OperandKind::Bigint => bcu_mir::OperandKind::Bigint,
        crate::OperandKind::Float => bcu_mir::OperandKind::Float,
        crate::OperandKind::String => bcu_mir::OperandKind::String,
        crate::OperandKind::Bool => bcu_mir::OperandKind::Bool,
    }
}

fn convert_bin_op(op: crate::BinOp) -> bcu_mir::BinOp {
    match op {
        crate::BinOp::Add => bcu_mir::BinOp::Add,
        crate::BinOp::Sub => bcu_mir::BinOp::Sub,
        crate::BinOp::Mul => bcu_mir::BinOp::Mul,
        crate::BinOp::Div => bcu_mir::BinOp::Div,
        crate::BinOp::Mod => bcu_mir::BinOp::Mod,
        crate::BinOp::Eq => bcu_mir::BinOp::Eq,
        crate::BinOp::Ne => bcu_mir::BinOp::Ne,
        crate::BinOp::Lt => bcu_mir::BinOp::Lt,
        crate::BinOp::Le => bcu_mir::BinOp::Le,
        crate::BinOp::Gt => bcu_mir::BinOp::Gt,
        crate::BinOp::Ge => bcu_mir::BinOp::Ge,
        crate::BinOp::BitAnd => bcu_mir::BinOp::BitAnd,
        crate::BinOp::BitOr => bcu_mir::BinOp::BitOr,
        crate::BinOp::BitXor => bcu_mir::BinOp::BitXor,
        crate::BinOp::Shl => bcu_mir::BinOp::Shl,
        crate::BinOp::Shr => bcu_mir::BinOp::Shr,
    }
}

fn convert_unary_op(op: crate::UnaryOp) -> bcu_mir::UnaryOp {
    match op {
        crate::UnaryOp::Not => bcu_mir::UnaryOp::Not,
        crate::UnaryOp::Neg(kind) => bcu_mir::UnaryOp::Neg(convert_operand_kind(kind)),
        crate::UnaryOp::Truthy => bcu_mir::UnaryOp::Truthy,
    }
}

// ============================================================================
// lower_package_to_bcu
// ============================================================================

struct MirFuncMeta {
    signature: Option<bcu_mir::RuntimeSignature>,
    origin: bcu_mir::FunctionOrigin,
    body_meta: Option<bcu_mir::FunctionMeta>,
    trace_passthrough: bool,
    native_key: Option<String>,
    loop_form: Option<FuncId>,
    synthetic: Option<(bcu_mir::SyntheticKind, u32)>,
}

/// Lower a complete source-backed package `root` into a Salsa-free [`BcuModule`]
/// from the current HIR/TIR/MIR queries at optimization level `opt`.
pub fn lower_package_to_bcu(
    db: &dyn crate::Db,
    root: SourceRoot,
    opt: OptLevel,
) -> Result<BcuModule, MirInternalError> {
    let mut interner = ModuleInterner::new(db, root);
    let lowering = RuntimeLowering::of(db, root);
    let root_files: Vec<SourceFile> = root.files(db).clone();

    // 1. Populate local nominal type definitions in reserved order.
    let mut local_type_defs = Vec::with_capacity(interner.local_type_specs.len());
    let local_type_count = interner.local_type_specs.len();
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
    let mut local_globals = Vec::with_capacity(interner.local_lets.len());
    let local_let_count = interner.local_lets.len();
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

    // 3. Populate local functions (declared functions, global initializers, `$init`).
    let mut local_funcs = Vec::with_capacity(interner.local_func_specs.len());
    let local_func_count = interner.local_func_specs.len();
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

        let local_func = match step {
            Step::Declared(func_loc) => {
                let mir = lower_function(db, func_loc, opt)
                    .as_ref()
                    .map_err(Clone::clone)?;
                let key = interner.source_func_key(func_loc);
                let src_file = func_loc.file(db);
                let bcu_file = interner.intern_file(src_file);
                let func_data = function_data(db, func_loc);
                let sig = interner.intern_signature(runtime_signature(db, func_loc));
                let origin =
                    bcu_function_origin(is_builtin_file(db, src_file), func_data.metadata.origin);
                let body_meta = if function_llm_meta(db, func_loc).is_some() {
                    Some(bcu_mir::FunctionMeta::Llm)
                } else if is_model_invoke(db, func_loc) {
                    Some(bcu_mir::FunctionMeta::ModelInvoke)
                } else {
                    None
                };
                let trace_passthrough = func_data.metadata.trace_passthrough;
                let native_key = matches!(mir.kind, crate::MirFunctionKind::Builtin(_))
                    .then(|| is_stdlib_root.then(|| native_key_for(db, func_loc)))
                    .flatten();
                let loop_form = crate::optimize::inline::loop_form(db, func_loc)
                    .map(|lf| interner.intern_func(DeclRef::Source(lf)));
                let body = interner.convert_mir_function(
                    mir,
                    MirFuncMeta {
                        signature: Some(sig),
                        origin,
                        body_meta,
                        trace_passthrough,
                        native_key,
                        loop_form,
                        synthetic: None,
                    },
                );
                LocalFunc {
                    key,
                    file: Some(bcu_file),
                    body,
                }
            }
            Step::GlobalInit(binding, global_id) => {
                let mir = lower_global_initializer(db, binding, opt)
                    .as_ref()
                    .map_err(Clone::clone)?;
                let bcu_file = interner.intern_file(binding.file(db));
                let body = interner.convert_mir_function(
                    mir,
                    MirFuncMeta {
                        signature: None,
                        origin: bcu_mir::FunctionOrigin::Internal,
                        body_meta: None,
                        trace_passthrough: false,
                        native_key: None,
                        loop_form: None,
                        synthetic: None,
                    },
                );
                LocalFunc {
                    key: FuncKey::GlobalInit(global_id),
                    file: Some(bcu_file),
                    body,
                }
            }
            Step::PackageInit => {
                let mir = lower_package_init(db, root)
                    .as_ref()
                    .map_err(Clone::clone)?
                    .as_ref()
                    .unwrap_or_else(|| {
                        unreachable!(
                            "PackageInit was reserved only when global_init_order is non-empty"
                        )
                    });
                let body = interner.convert_mir_function(
                    mir,
                    MirFuncMeta {
                        signature: None,
                        origin: bcu_mir::FunctionOrigin::Internal,
                        body_meta: None,
                        trace_passthrough: false,
                        native_key: None,
                        loop_form: None,
                        synthetic: None,
                    },
                );
                LocalFunc {
                    key: FuncKey::PackageInit,
                    file: None,
                    body,
                }
            }
        };
        local_funcs.push(local_func);
    }

    // 4. Package-local `implements` rules.
    let mut impl_rules = Vec::new();
    for &file in &root_files {
        for &block in file_impls(db, file) {
            let Some(rule) = impl_rule(db, block) else {
                continue;
            };
            impl_rules.push(interner.convert_impl_rule(rule));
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

// ============================================================================
// BcuResolver
// ============================================================================

/// Error returned when binding a [`BcuModule`]'s dependency table against a
/// database fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BcuResolveError {
    MissingPrelude(baml_base::LangPackage),
    MissingEdge { from: String, edge: Name },
    InvalidTransitiveVia { slot: u32, via: u32 },
}

impl std::fmt::Display for BcuResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingPrelude(pkg) => {
                write!(
                    f,
                    "prelude package `{pkg:?}` is not installed in this database"
                )
            }
            Self::MissingEdge { from, edge } => {
                write!(f, "dependency edge `{edge}` not found on package `{from}`")
            }
            Self::InvalidTransitiveVia { slot, via } => write!(
                f,
                "transitive dependency slot {slot} references unresolved parent slot {via}"
            ),
        }
    }
}

impl std::error::Error for BcuResolveError {}

/// Resolved target of a [`FuncId`] in a [`BcuModule`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedFunc<'db> {
    Function(FunctionRef<'db>),
    GlobalInit(GlobalRef<'db>),
    PackageInit(SourceRoot),
    TestInit(SourceRoot),
}

/// Reverse resolver from a [`BcuModule`]'s flat `u32` IDs back to Salsa/HIR/TIR
/// database identities (`SourceRoot`, `SourceFile`, `Span`, `DeclName`,
/// `ClassRef`, `EnumRef`, `InterfaceRef`, `AliasRef`, `GlobalRef`, `FunctionRef`).
pub struct BcuResolver<'a, 'db> {
    db: &'db dyn crate::Db,
    root: SourceRoot,
    module: &'a BcuModule,
    /// `slot_roots[slot.0 as usize]` = `SourceRoot` bound to `slot`.
    slot_roots: Vec<SourceRoot>,
    /// `files[bcu_file_id.as_usize()]` = matching `SourceFile` in `db`, if any.
    files: Vec<Option<SourceFile>>,
}

impl<'a, 'db> BcuResolver<'a, 'db> {
    /// Bind every [`DepSlot`] and [`BcuFileId`] of `module` against `db` rooted
    /// at `root`.
    pub fn new(
        db: &'db dyn crate::Db,
        root: SourceRoot,
        module: &'a BcuModule,
    ) -> Result<Self, BcuResolveError> {
        let lang = lang_roots(db);
        let mut slot_roots = Vec::with_capacity(module.dependencies.len() + 1);
        slot_roots.push(root); // DepSlot::SELF

        for (index, locator) in module.dependencies.iter().enumerate() {
            let bound = match locator {
                Locator::Prelude(lang_pkg) => lang
                    .get(*lang_pkg)
                    .ok_or(BcuResolveError::MissingPrelude(*lang_pkg))?,
                Locator::Direct { edge, .. } => edge_table(db, root)
                    .iter()
                    .find_map(|(name, target)| (name == edge).then_some(*target))
                    .ok_or_else(|| BcuResolveError::MissingEdge {
                        from: root.path(db).display().to_string(),
                        edge: edge.clone(),
                    })?,
                Locator::Transitive { via, edge } => {
                    let parent = *slot_roots.get(via.0 as usize).ok_or(
                        BcuResolveError::InvalidTransitiveVia {
                            slot: DepSlot::of_dependency_index(index).0,
                            via: via.0,
                        },
                    )?;
                    edge_table(db, parent)
                        .iter()
                        .find_map(|(name, target)| (name == edge).then_some(*target))
                        .ok_or_else(|| BcuResolveError::MissingEdge {
                            from: parent.path(db).display().to_string(),
                            edge: edge.clone(),
                        })?
                }
            };
            slot_roots.push(bound);
        }

        // Index own files first, then visible packages' files, then all roots'
        // files (so O2 foreign spans resolve too).
        let mut path_to_file: HashMap<String, SourceFile> = HashMap::new();
        for &file in root.files(db) {
            path_to_file.insert(relative_source_path(db, file), file);
        }
        for &dep_root in &slot_roots[1..] {
            for &file in dep_root.files(db) {
                path_to_file
                    .entry(relative_source_path(db, file))
                    .or_insert(file);
            }
        }
        for &pkg_root in visible_packages(db, root) {
            for &file in pkg_root.files(db) {
                path_to_file
                    .entry(relative_source_path(db, file))
                    .or_insert(file);
            }
        }
        let files = module
            .files
            .iter()
            .map(|rel| path_to_file.get(rel).copied())
            .collect();

        Ok(Self {
            db,
            root,
            module,
            slot_roots,
            files,
        })
    }

    /// Resolve a [`DepSlot`] to its bound [`SourceRoot`].
    pub fn resolve_slot(&self, slot: DepSlot) -> Option<SourceRoot> {
        self.slot_roots.get(slot.0 as usize).copied()
    }

    /// Resolve a [`BcuFileId`] back to its [`SourceFile`].
    pub fn resolve_file(&self, file: BcuFileId) -> Option<SourceFile> {
        self.files.get(file.as_usize()).copied().flatten()
    }

    /// Resolve a [`BcuSpan`] back to a `baml_base::Span`.
    pub fn resolve_span(&self, span: BcuSpan) -> Option<Span> {
        let source_file = self.resolve_file(span.file)?;
        Some(Span::new(
            source_file.file_id(self.db),
            text_size::TextRange::new(span.start.into(), span.end.into()),
        ))
    }

    /// Resolve a [`WireName`] to its [`DeclName`].
    pub fn resolve_wire_name(&self, wn: &WireName) -> Option<DeclName> {
        let root = self.resolve_slot(wn.slot())?;
        Some(DeclName::in_root(
            root,
            wn.namespace().clone(),
            wn.name().clone(),
        ))
    }

    /// Resolve a [`TypeDefId`] to its [`DeclName`].
    pub fn resolve_type_def(&self, id: TypeDefId) -> Option<DeclName> {
        match self.module.type_defs.get(id)? {
            TableEntry::Local(local) => Some(DeclName::in_root(
                self.root,
                local.namespace.clone(),
                local.name.clone(),
            )),
            TableEntry::Import(import_ref) => self.resolve_wire_name(import_ref.wire_name()),
        }
    }

    /// Resolve a [`TypeDefId`] to a [`ClassRef`].
    pub fn resolve_class(&self, id: TypeDefId) -> Option<ClassRef<'db>> {
        let decl = self.resolve_type_def(id)?;
        layout::class_ref_of(self.db, &decl)
    }

    /// Resolve a [`TypeDefId`] to an [`EnumRef`].
    pub fn resolve_enum(&self, id: TypeDefId) -> Option<EnumRef<'db>> {
        let decl = self.resolve_type_def(id)?;
        layout::enum_ref_of(self.db, &decl)
    }

    /// Resolve a [`TypeDefId`] to an [`InterfaceRef`].
    pub fn resolve_interface(&self, id: TypeDefId) -> Option<InterfaceRef<'db>> {
        let decl = self.resolve_type_def(id)?;
        layout::interface_ref_of(self.db, &decl)
    }

    /// Resolve a [`TypeDefId`] to an [`AliasRef`].
    pub fn resolve_alias(&self, id: TypeDefId) -> Option<AliasRef<'db>> {
        let decl = self.resolve_type_def(id)?;
        layout::alias_ref_of(self.db, &decl)
    }

    /// Resolve a [`GlobalId`] to its [`DeclName`].
    pub fn resolve_global_name(&self, id: GlobalId) -> Option<DeclName> {
        match self.module.globals.get(id)? {
            TableEntry::Local(local) => Some(DeclName::in_root(
                self.root,
                local.namespace.clone(),
                local.name.clone(),
            )),
            TableEntry::Import(import_ref) => self.resolve_wire_name(import_ref.wire_name()),
        }
    }

    /// Resolve a [`GlobalId`] to its [`GlobalRef`].
    pub fn resolve_global(&self, id: GlobalId) -> Option<GlobalRef<'db>> {
        let decl = self.resolve_global_name(id)?;
        let target_root = decl.root();
        if is_served_from_interface(self.db, target_root) {
            return mounted_let_named(self.db, target_root, decl.namespace(), decl.name())
                .map(DeclRef::External);
        }
        if let Some(Definition::Let(let_loc)) =
            package_items(self.db, target_root).lookup_value(decl.namespace(), decl.name())
        {
            return Some(DeclRef::Source(let_loc));
        }
        // Fallback scan for synthetic/internal `let`s (e.g. `$tests` / `$tests_<file>`).
        for &file in target_root.files(self.db) {
            for &binding in file_lets(self.db, file) {
                let head = qualify_def(
                    self.db,
                    Definition::Let(binding),
                    &let_data(self.db, binding).name,
                );
                if head == decl {
                    return Some(DeclRef::Source(binding));
                }
            }
        }
        None
    }

    /// Resolve a [`FuncId`] to its [`ResolvedFunc`].
    pub fn resolve_func(&self, id: FuncId) -> Option<ResolvedFunc<'db>> {
        let key = match self.module.funcs.get(id)? {
            TableEntry::Local(local) => &local.key,
            TableEntry::Import(key) => key,
        };
        self.resolve_func_key(key)
    }

    /// Resolve a [`FuncId`] to a [`FunctionRef`], returning `None` for
    /// `GlobalInit`, `PackageInit`, and `TestInit`.
    pub fn resolve_function_ref(&self, id: FuncId) -> Option<FunctionRef<'db>> {
        match self.resolve_func(id)? {
            ResolvedFunc::Function(func_ref) => Some(func_ref),
            _ => None,
        }
    }

    /// Resolve a [`FuncKey`] to its [`ResolvedFunc`].
    pub fn resolve_func_key(&self, key: &FuncKey) -> Option<ResolvedFunc<'db>> {
        let db = self.db;
        match key {
            FuncKey::Free(wn) => {
                let decl = self.resolve_wire_name(wn)?;
                let target_root = decl.root();
                if is_served_from_interface(db, target_root) {
                    return baml_compiler2_hir_ty::extern_loc::extern_function_named(
                        db,
                        target_root,
                        decl.namespace(),
                        decl.name(),
                    )
                    .map(|ext| ResolvedFunc::Function(DeclRef::External(ext)));
                }
                if let Some(Definition::Function(func_loc)) =
                    package_items(db, target_root).lookup_value(decl.namespace(), decl.name())
                {
                    return Some(ResolvedFunc::Function(DeclRef::Source(func_loc)));
                }
                // Fallback scan for internal / companion / test-initializer free functions.
                for &file in target_root.files(db) {
                    for &func_loc in file_functions(db, file) {
                        if method_owner(db, func_loc).is_some() {
                            continue;
                        }
                        let head = qualify_def(
                            db,
                            Definition::Function(func_loc),
                            &function_data(db, func_loc).name,
                        );
                        if head == decl {
                            return Some(ResolvedFunc::Function(DeclRef::Source(func_loc)));
                        }
                    }
                }
                None
            }
            FuncKey::Method { class, name } => match self.resolve_class(*class)? {
                DeclRef::Source(class_loc) => class_data(db, class_loc)
                    .methods
                    .iter()
                    .copied()
                    .find(|&m| function_data(db, m).name == *name)
                    .map(|m| ResolvedFunc::Function(DeclRef::Source(m))),
                DeclRef::External(ext_class) => extern_class_method(db, ext_class.head(db), name)
                    .map(|ext| ResolvedFunc::Function(DeclRef::External(ext))),
            },
            FuncKey::InterfaceDefault { interface, name } => {
                match self.resolve_interface(*interface)? {
                    DeclRef::Source(iface_loc) => interface_data(db, iface_loc)
                        .methods
                        .iter()
                        .copied()
                        .find(|&m| function_data(db, m).name == *name)
                        .map(|m| ResolvedFunc::Function(DeclRef::Source(m))),
                    DeclRef::External(ext_iface) => {
                        extern_interface_method(db, ext_iface.head(db), name)
                            .map(|ext| ResolvedFunc::Function(DeclRef::External(ext)))
                    }
                }
            }
            FuncKey::ImplMethod {
                slot,
                impl_key,
                name,
            } => {
                let target_root = self.resolve_slot(*slot)?;
                let target_key = self.resolve_impl_key(impl_key)?;
                if is_served_from_interface(db, target_root) {
                    let iface = package_interface(db, target_root);
                    for row in &iface.impls {
                        let identity = exported_impl_identity(row);
                        if decl_impl_key_from_identity(db, target_root, &identity) == target_key {
                            let block = extern_impl_block(db, target_root, identity)?;
                            return extern_impl_method(db, block, name)
                                .map(|ext| ResolvedFunc::Function(DeclRef::External(ext)));
                        }
                    }
                    return None;
                }
                for &file in target_root.files(db) {
                    for &block in file_impls(db, file) {
                        if decl_impl_key_for_source_block(db, block).as_ref() == Some(&target_key) {
                            return impl_block_data(db, block)
                                .methods
                                .iter()
                                .copied()
                                .find(|&m| function_data(db, m).name == *name)
                                .map(|m| ResolvedFunc::Function(DeclRef::Source(m)));
                        }
                    }
                }
                None
            }
            FuncKey::GlobalInit(global_id) => {
                let global = self.resolve_global(*global_id)?;
                Some(ResolvedFunc::GlobalInit(global))
            }
            FuncKey::PackageInit => Some(ResolvedFunc::PackageInit(self.root)),
            FuncKey::TestInit => Some(ResolvedFunc::TestInit(self.root)),
        }
    }

    // ── Type reverse-mapping helpers ────────────────────────────────────────

    /// Resolve a `baml_bcu::mir::RuntimeTy` back to compiler `crate::RuntimeTy`.
    pub fn resolve_runtime_ty(&self, ty: &bcu_mir::RuntimeTy) -> Option<crate::RuntimeTy> {
        let mut missing = false;
        let mapped = ty.map_heads(&mut |id: &TypeDefId| {
            self.resolve_type_def(*id).unwrap_or_else(|| {
                missing = true;
                DeclName::in_root(self.root, Vec::new(), Name::new("<unresolved>"))
            })
        });
        (!missing).then_some(mapped)
    }

    /// Resolve a `baml_bcu::mir::RealizedTy` back to compiler `crate::RealizedTy`.
    pub fn resolve_realized_ty(&self, ty: &bcu_mir::RealizedTy) -> Option<crate::RealizedTy> {
        let mut missing = false;
        let mapped = ty.map_heads(&mut |id: &TypeDefId| {
            self.resolve_type_def(*id).unwrap_or_else(|| {
                missing = true;
                DeclName::in_root(self.root, Vec::new(), Name::new("<unresolved>"))
            })
        });
        (!missing).then_some(mapped)
    }

    /// Resolve a `baml_bcu::mir::TyTemplate` back to compiler `crate::TyTemplate`.
    pub fn resolve_template(&self, ty: &bcu_mir::TyTemplate) -> Option<crate::TyTemplate> {
        let mut missing = false;
        let mapped = ty.map_heads(&mut |id: &TypeDefId| {
            self.resolve_type_def(*id).unwrap_or_else(|| {
                missing = true;
                DeclName::in_root(self.root, Vec::new(), Name::new("<unresolved>"))
            })
        });
        (!missing).then_some(mapped)
    }

    /// Resolve a `baml_bcu::mir::TyTemplateInterface` back to compiler
    /// `crate::TyTemplateInterface`.
    pub fn resolve_template_interface(
        &self,
        iface: &bcu_mir::TyTemplateInterface,
    ) -> Option<crate::TyTemplateInterface> {
        let mut missing = false;
        let mapped = iface.map_heads(&mut |id: &TypeDefId| {
            self.resolve_type_def(*id).unwrap_or_else(|| {
                missing = true;
                DeclName::in_root(self.root, Vec::new(), Name::new("<unresolved>"))
            })
        });
        (!missing).then_some(mapped)
    }

    fn resolve_bound(
        &self,
        bound: &bcu_mir::RuntimeInterfaceBound,
    ) -> Option<RuntimeInterfaceBound> {
        Some(RuntimeInterfaceBound {
            interface: self.resolve_type_def(bound.interface)?,
            args: bound
                .args
                .iter()
                .map(|a| self.resolve_template(a))
                .collect::<Option<Vec<_>>>()?,
            assoc: bound
                .assoc
                .iter()
                .map(|(n, t)| Some((n.clone(), self.resolve_template(t)?)))
                .collect::<Option<Vec<_>>>()?,
        })
    }

    fn resolve_impl_key(&self, key: &bcu_mir::ImplKey) -> Option<DeclImplKey> {
        Some(DeclImplKey {
            interface: self.resolve_type_def(key.interface)?,
            for_ty_pattern: self.resolve_template(&key.for_ty_pattern)?,
            interface_args: key
                .interface_args
                .iter()
                .map(|a| self.resolve_template(a))
                .collect::<Option<Vec<_>>>()?,
            generic_param_bounds: key
                .generic_param_bounds
                .iter()
                .map(|bounds| {
                    bounds
                        .iter()
                        .map(|b| self.resolve_bound(b))
                        .collect::<Option<Vec<_>>>()
                })
                .collect::<Option<Vec<_>>>()?,
        })
    }
}

// ============================================================================
// Tests: multi-file/multi-package fixture + full stdlib round-trip & parity
// ============================================================================

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        path::{Component, Path, PathBuf},
        sync::atomic::{AtomicU32, Ordering},
    };

    use baml_base::{
        Dependency, FileId, Name, SourceFile, SourceRoot, SourceRootKind, SourceRootTable,
    };
    use salsa::Setter;

    use super::*;

    #[salsa::db]
    struct BridgeTestDb {
        storage: salsa::Storage<BridgeTestDb>,
        next_file_id: AtomicU32,
        roots: Option<SourceRootTable>,
        lang_roots: Option<baml_compiler2_hir::inputs::LangRootsInput>,
        prelude: Vec<Dependency>,
    }

    impl BridgeTestDb {
        fn new_with_stdlib() -> (Self, Vec<(String, SourceRoot)>) {
            let mut db = Self {
                storage: salsa::Storage::default(),
                next_file_id: AtomicU32::new(0),
                roots: None,
                lang_roots: None,
                prelude: Vec::new(),
            };
            let stdlib_roots = db.install_stdlib_sources();
            (db, stdlib_roots)
        }

        fn install_stdlib_sources(&mut self) -> Vec<(String, SourceRoot)> {
            struct StdPkg {
                name: &'static str,
                prelude: bool,
                deps: Vec<(Name, &'static str)>,
            }
            let known: Vec<&'static str> = baml_builtins2::MANIFESTS
                .iter()
                .map(|m| m.package)
                .collect();

            let mut pending: Vec<StdPkg> = baml_builtins2::MANIFESTS
                .iter()
                .map(|manifest| {
                    let table: toml::Value =
                        toml::from_str(manifest.contents).expect("valid stdlib baml.toml");
                    let prelude = table
                        .get("package")
                        .and_then(|p| p.get("prelude"))
                        .and_then(toml::Value::as_bool)
                        .unwrap_or(false);
                    let mut deps = Vec::new();
                    if let Some(dep_table) =
                        table.get("dependencies").and_then(toml::Value::as_table)
                    {
                        for (edge, spec) in dep_table {
                            let rel_path = spec
                                .get("path")
                                .and_then(toml::Value::as_str)
                                .expect("stdlib dep has path");
                            let joined = lexically_normalize(
                                &PathBuf::from(format!("<builtin>/{}", manifest.package))
                                    .join(rel_path),
                            );
                            let target = joined
                                .strip_prefix("<builtin>")
                                .ok()
                                .and_then(Path::to_str)
                                .and_then(|s| known.iter().copied().find(|k| *k == s))
                                .unwrap_or_else(|| {
                                    panic!(
                                        "stdlib `{}` dep `{edge}` -> `{rel_path}` not found",
                                        manifest.package
                                    )
                                });
                            deps.push((Name::new(edge.as_str()), target));
                        }
                    }
                    StdPkg {
                        name: manifest.package,
                        prelude,
                        deps,
                    }
                })
                .collect();

            // Topological sort (Kahn), preserving manifest order.
            let mut ordered = Vec::with_capacity(pending.len());
            let mut placed: Vec<&'static str> = Vec::new();
            while !pending.is_empty() {
                let idx = pending
                    .iter()
                    .position(|p| p.deps.iter().all(|(_, t)| placed.contains(t)))
                    .expect("acyclic stdlib");
                let pkg = pending.remove(idx);
                placed.push(pkg.name);
                ordered.push(pkg);
            }

            let mut root_map: HashMap<&'static str, SourceRoot> = HashMap::new();
            let mut all_roots: Vec<SourceRoot> = Vec::new();
            let mut named_roots: Vec<(String, SourceRoot)> = Vec::new();
            let mut prelude_deps: Vec<Dependency> = Vec::new();

            for pkg in ordered {
                let dependencies: Vec<Dependency> = pkg
                    .deps
                    .iter()
                    .map(|(edge, target)| Dependency {
                        name: edge.clone(),
                        root: root_map[target],
                    })
                    .collect();
                let root = SourceRoot::new(
                    self,
                    PathBuf::from(format!("<builtin>/{}", pkg.name)),
                    SourceRootKind::Stdlib,
                    Some(Name::new(pkg.name)),
                    Vec::new(),
                    None,
                    dependencies,
                );
                let files: Vec<SourceFile> = baml_builtins2::ALL
                    .iter()
                    .filter(|b| b.package == pkg.name)
                    .map(|b| {
                        let fid = FileId::new(self.next_file_id.fetch_add(1, Ordering::SeqCst));
                        SourceFile::new(
                            self,
                            b.contents.to_owned(),
                            PathBuf::from(b.virtual_path()),
                            fid,
                            root,
                        )
                    })
                    .collect();
                root.set_files(self).to(files);
                root_map.insert(pkg.name, root);
                all_roots.push(root);
                named_roots.push((pkg.name.to_owned(), root));
                if pkg.prelude {
                    prelude_deps.push(Dependency {
                        name: Name::new(pkg.name),
                        root,
                    });
                }
            }

            let lang = baml_base::LangPackage::ALL
                .into_iter()
                .filter_map(|pkg| root_map.get(pkg.manifest_name()).map(|&root| (pkg, root)))
                .fold(baml_base::LangRoots::default(), |lang, (pkg, root)| {
                    lang.with(pkg, root)
                });
            self.lang_roots = Some(baml_compiler2_hir::inputs::LangRootsInput::new(self, lang));
            self.roots = Some(SourceRootTable::new(self, all_roots));
            self.prelude = prelude_deps;
            named_roots
        }

        fn add_package(
            &mut self,
            path: impl Into<PathBuf>,
            kind: SourceRootKind,
            self_name: Option<&str>,
            extra_deps: Vec<(&str, SourceRoot)>,
        ) -> SourceRoot {
            let mut deps = self.prelude.clone();
            for (edge, target) in extra_deps {
                deps.push(Dependency {
                    name: Name::new(edge),
                    root: target,
                });
            }
            let root = SourceRoot::new(
                self,
                path.into(),
                kind,
                self_name.map(Name::new),
                Vec::new(),
                None,
                deps,
            );
            let table = self.roots.expect("roots initialized");
            let mut roots = table.roots(self).clone();
            roots.push(root);
            table.set_roots(self).to(roots);
            root
        }

        fn add_file(
            &mut self,
            root: SourceRoot,
            path: impl Into<PathBuf>,
            content: &str,
        ) -> SourceFile {
            let fid = FileId::new(self.next_file_id.fetch_add(1, Ordering::SeqCst));
            let file = SourceFile::new(self, content.to_owned(), path.into(), fid, root);
            let mut files = root.files(self).clone();
            files.push(file);
            root.set_files(self).to(files);
            file
        }
    }

    #[salsa::db]
    impl salsa::Database for BridgeTestDb {}

    #[salsa::db]
    impl baml_compiler2_hir::Db for BridgeTestDb {
        fn source_roots(&self) -> SourceRootTable {
            self.roots.expect("roots initialized")
        }

        fn lang_roots_input(&self) -> Option<baml_compiler2_hir::inputs::LangRootsInput> {
            self.lang_roots
        }
    }

    #[salsa::db]
    impl crate::Db for BridgeTestDb {}

    fn lexically_normalize(path: &Path) -> PathBuf {
        let mut out = PathBuf::new();
        for comp in path.components() {
            match comp {
                Component::CurDir => {}
                Component::ParentDir => {
                    out.pop();
                }
                other => out.push(other),
            }
        }
        out
    }

    /// Strip quoted string literals (`"..."`) so we inspect only `.bcu`
    /// structural syntax for forbidden sigils (`@`, `::`, `#`), while not
    /// false-positiving on real BAML/stdlib string constants (e.g. `"foo@bar"`).
    fn strip_string_literals(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if c == '"' {
                out.push('"');
                let mut escaped = false;
                for sc in chars.by_ref() {
                    if escaped {
                        escaped = false;
                    } else if sc == '\\' {
                        escaped = true;
                    } else if sc == '"' {
                        out.push('"');
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    fn check_fn_spans(func: &bcu_mir::MirFunction, check: &dyn Fn(Option<BcuSpan>, &str)) {
        check(func.span, "fn");
        for scope in &func.inline_scopes {
            check(scope.call_span, "inline_scope");
        }
        if let bcu_mir::MirFunctionKind::Bytecode(body) = &func.kind {
            for local in &body.locals {
                check(local.span, "local");
                check(local.scope_span, "local scope");
            }
            for block in &body.blocks {
                check(block.span, "block");
                check(block.terminator_span, "terminator");
                for stmt in &block.statements {
                    check(stmt.span, "statement");
                }
            }
        }
        for lambda in &func.lambdas {
            check_fn_spans(lambda, check);
        }
    }

    /// Run all 4 parity & round-trip assertions on a single lowered `BcuModule`.
    fn verify_bcu_module(
        db: &BridgeTestDb,
        root: SourceRoot,
        pkg_label: &str,
        module: &BcuModule,
        strict_no_sigils_anywhere: bool,
    ) {
        // 1. Structural validation (package mode: no DepSlot::SELF imports).
        module
            .validate(false)
            .unwrap_or_else(|e| panic!("[{pkg_label}] BcuModule::validate(false) failed: {e}"));

        // 2. Lossless Borsh + artifact envelope round-trip.
        let encoded = module
            .encode_artifact()
            .unwrap_or_else(|e| panic!("[{pkg_label}] encode_artifact failed: {e}"));
        let decoded = BcuModule::decode_artifact(&encoded)
            .unwrap_or_else(|e| panic!("[{pkg_label}] decode_artifact failed: {e}"));
        assert_eq!(
            &decoded, module,
            "[{pkg_label}] artifact round-trip mismatch"
        );
        assert_eq!(
            baml_artifact::payload_digest(baml_artifact::ArtifactKind::BcuModule, &encoded)
                .expect("valid envelope"),
            module.payload_digest(),
            "[{pkg_label}] payload digest mismatch"
        );

        // 3. Deterministic, sigil-free text printer.
        let text = module.format_text();
        assert!(!text.is_empty(), "[{pkg_label}] empty format_text");
        let check_text = if strict_no_sigils_anywhere {
            text.clone()
        } else {
            strip_string_literals(&text)
        };
        assert!(
            !check_text.contains('@'),
            "[{pkg_label}] forbidden '@' sigil in .bcu syntax:\n{text}"
        );
        assert!(
            !check_text.contains("::"),
            "[{pkg_label}] forbidden '::' sigil in .bcu syntax:\n{text}"
        );
        assert!(
            !check_text.contains('#'),
            "[{pkg_label}] forbidden '#' sigil in .bcu syntax:\n{text}"
        );

        // 4. BcuResolver resolves every DepSlot, file, TypeDefId, GlobalId, and FuncId.
        let resolver = BcuResolver::new(db, root, module)
            .unwrap_or_else(|e| panic!("[{pkg_label}] BcuResolver::new failed: {e}"));

        assert_eq!(resolver.resolve_slot(DepSlot::SELF), Some(root));
        for idx in 0..module.dependencies.len() {
            let slot = DepSlot::of_dependency_index(idx);
            let dep_root = resolver
                .resolve_slot(slot)
                .unwrap_or_else(|| panic!("[{pkg_label}] unresolved DepSlot({})", slot.0));
            if let Locator::Direct { digest, .. } = &module.dependencies[idx] {
                assert_eq!(
                    *digest,
                    interface_digest(db, dep_root),
                    "[{pkg_label}] direct dep digest mismatch for slot {}",
                    slot.0
                );
            }
        }

        for idx in 0..module.files.len() {
            let fid = BcuFileId::new(u32::try_from(idx).unwrap());
            assert!(
                resolver.resolve_file(fid).is_some(),
                "[{pkg_label}] unresolved file f{idx} = {:?}",
                module.files[idx]
            );
        }

        for idx in 0..module.type_defs.len() {
            let id = TypeDefId::new(u32::try_from(idx).unwrap());
            let decl = resolver
                .resolve_type_def(id)
                .unwrap_or_else(|| panic!("[{pkg_label}] unresolved TypeDefId({idx})"));
            let resolved_any = resolver.resolve_class(id).is_some()
                || resolver.resolve_enum(id).is_some()
                || resolver.resolve_interface(id).is_some()
                || resolver.resolve_alias(id).is_some();
            assert!(
                resolved_any,
                "[{pkg_label}] TypeDefId({idx}) ({}) resolved to no class/enum/interface/alias",
                decl.name()
            );
            if let Some(TableEntry::Local(local)) = module.type_defs.get(id) {
                match &local.decl {
                    LocalTypeDecl::Class(_) => assert!(resolver.resolve_class(id).is_some()),
                    LocalTypeDecl::Enum(_) => assert!(resolver.resolve_enum(id).is_some()),
                    LocalTypeDecl::Interface(_) => {
                        assert!(resolver.resolve_interface(id).is_some());
                    }
                    LocalTypeDecl::RecursiveTypeAlias { .. } => {
                        assert!(resolver.resolve_alias(id).is_some());
                    }
                }
            }
        }

        for idx in 0..module.globals.len() {
            let id = GlobalId::new(u32::try_from(idx).unwrap());
            assert!(
                resolver.resolve_global_name(id).is_some(),
                "[{pkg_label}] unresolved GlobalId({idx}) name"
            );
            assert!(
                resolver.resolve_global(id).is_some(),
                "[{pkg_label}] unresolved GlobalId({idx}) ref"
            );
        }

        for idx in 0..module.funcs.len() {
            let id = FuncId::new(u32::try_from(idx).unwrap());
            let resolved = resolver
                .resolve_func(id)
                .unwrap_or_else(|| panic!("[{pkg_label}] unresolved FuncId({idx})"));
            let key = match module.funcs.get(id).unwrap() {
                TableEntry::Local(l) => &l.key,
                TableEntry::Import(k) => k,
            };
            match key {
                FuncKey::Free(_)
                | FuncKey::Method { .. }
                | FuncKey::InterfaceDefault { .. }
                | FuncKey::ImplMethod { .. } => {
                    assert!(
                        matches!(resolved, ResolvedFunc::Function(_)),
                        "[{pkg_label}] FuncId({idx}) expected Function, got {resolved:?}"
                    );
                }
                FuncKey::GlobalInit(_) => {
                    assert!(matches!(resolved, ResolvedFunc::GlobalInit(_)));
                }
                FuncKey::PackageInit => {
                    assert_eq!(resolved, ResolvedFunc::PackageInit(root));
                }
                FuncKey::TestInit => {
                    assert_eq!(resolved, ResolvedFunc::TestInit(root));
                }
            }
        }

        // 5. ImplRule methods agree with LocalFunc keys.
        for rule in &module.impl_rules {
            let expected_key = rule.key();
            for (method_name, func_id) in &rule.methods {
                let local_func = module
                    .funcs
                    .get_local(*func_id)
                    .unwrap_or_else(|| panic!("[{pkg_label}] impl method is not local"));
                assert_eq!(
                    local_func.key,
                    FuncKey::ImplMethod {
                        slot: DepSlot::SELF,
                        impl_key: Box::new(expected_key.clone()),
                        name: method_name.clone(),
                    },
                    "[{pkg_label}] ImplRule key disagrees with LocalFunc key"
                );
            }
        }

        // 6. Every BcuSpan across globals and functions resolves cleanly back to a `baml_base::Span`.
        let check_span = |opt_span: Option<BcuSpan>, what: &str| {
            if let Some(span) = opt_span {
                assert!(
                    resolver.resolve_span(span).is_some(),
                    "[{pkg_label}] unresolved span {span:?} on {what}"
                );
            }
        };
        for g in module.globals.locals() {
            check_span(g.span, "local global");
        }
        for lf in module.funcs.locals() {
            check_fn_spans(&lf.body, &check_span);
        }
    }

    #[test]
    fn round_trip_all_stdlib_packages_o0() {
        let (db, stdlib_roots) = BridgeTestDb::new_with_stdlib();
        assert!(
            !stdlib_roots.is_empty(),
            "expected embedded stdlib packages"
        );
        for (name, root) in &stdlib_roots {
            let module = lower_package_to_bcu(&db, *root, OptLevel::Zero)
                .unwrap_or_else(|e| panic!("lowering stdlib `{name}` failed: {e}"));
            verify_bcu_module(&db, *root, &format!("stdlib:{name}@O0"), &module, false);
        }
    }

    #[test]
    fn round_trip_rich_multi_file_multi_package_fixture_o0_and_o2() {
        let (mut db, _stdlib) = BridgeTestDb::new_with_stdlib();

        // Package C (transitive dependency): defines a shared type and helper.
        let pkg_c = db.add_package(
            "/deps/core",
            SourceRootKind::Dependency,
            Some("core"),
            vec![],
        );
        db.add_file(
            pkg_c,
            "/deps/core/core.baml",
            r#"
class Tag {
  label string @description("A core tag")
}

function make_tag(s: string) -> Tag {
  Tag { label: s }
}
"#,
        );

        // Package B (direct dependency of app, depends on core): defines an
        // interface, a class, and a global.
        let pkg_b = db.add_package(
            "/deps/lib",
            SourceRootKind::Dependency,
            Some("lib"),
            vec![("core", pkg_c)],
        );
        db.add_file(
            pkg_b,
            "/deps/lib/lib.baml",
            r#"
interface Describable {
  function describe(self) -> string throws never
  function banner(self) -> string throws never {
    self.describe()
  }
}

class Tagged {
  tag core.Tag
}

const LIB_PREFIX: string = "LIB";

function wrap_tag(s: string) -> Tagged {
  Tagged { tag: core.make_tag(s) }
}
"#,
        );

        // Package A (workspace app, multi-file, depends on lib): exercises all
        // BAML features: attrs, cleanup, generics, enums, interfaces + defaults
        // + out-of-body implements, recursive alias, lambdas/closures, globals
        // + `$init`, `test` blocks, stdlib calls, and transitive types.
        let app = db.add_package(
            "/app",
            SourceRootKind::Workspace,
            Some("app"),
            vec![("lib", pkg_b)],
        );
        db.add_file(
            app,
            "/app/types.baml",
            r#"
/// A documented resource class.
class Resource<T> {
  id int @description("Numeric ID") @alias("resource_id") @json.rename("resourceId")
  secret string @trace.redact
  payload T
  note string?

  function get_id(self) -> int throws never {
    self.id
  }

  function cleanup(self) -> null throws never {
    null
  }
}

enum Status {
  Active @description("Currently active") @alias("active")
  Paused @skip
  Done
}

type JsonNode = int | string | JsonNode[]

interface Printable {
  label string
  function fmt(self) -> string throws never
  function fmt_loud(self) -> string throws never {
    self.fmt() + "!"
  }
}

class Entry {
  label string
  implements Printable {
    function fmt(self) -> string throws never {
      self.label
    }
  }
}

implements lib.Describable for Entry {
  function describe(self) -> string throws never {
    lib.LIB_PREFIX + ":" + self.label
  }
}
"#,
        );
        db.add_file(
            app,
            "/app/logic.baml",
            r#"
const BASE_COUNT: int = 10;
const DERIVED_COUNT: int = BASE_COUNT + 5;

function apply_closure(x: int) -> int {
  let factor = 2;
  let f = (v: int) -> int { v * factor + DERIVED_COUNT };
  f(x)
}

function run_all() -> string {
  let r = Resource<string> { id: 1, secret: "shh", payload: "ok", note: null };
  let e = Entry { label: r.payload };
  let t = lib.wrap_tag(e.banner());
  let tags = [t.tag];
  let arr = [1, 2, 3];
  let doubled = arr.map((n: int) -> int { n * 2 });
  let _n = doubled.length() + apply_closure(r.get_id());
  let _s = Status.Active;
  let _j: JsonNode = [1, "two", [3]];
  e.fmt_loud() + " " + tags[0].label
}

test "smoke_test" {
  let out = run_all();
  assert.is_true(out.length() > 0)
}
"#,
        );

        // Ensure every function in the fixture type-checks cleanly before lowering.
        for (label, root) in [("core", pkg_c), ("lib", pkg_b), ("app", app)] {
            for &file in root.files(&db) {
                for &func in file_functions(&db, file) {
                    if is_required_interface_method(&db, func) {
                        continue;
                    }
                    let infer = baml_compiler2_hir_ty::infer::infer_body(
                        &db,
                        baml_compiler2_hir::body::BodyOwnerId::Function(func),
                    );
                    let errs: Vec<_> = infer
                        .diagnostics
                        .iter()
                        .filter(|d| {
                            d.severity
                                == baml_compiler2_hir_ty::diagnostics::DiagnosticSeverity::Error
                        })
                        .collect();
                    assert!(
                        errs.is_empty(),
                        "[{label}] function `{}` has type errors: {errs:#?}",
                        function_data(&db, func).name
                    );
                }
            }
        }

        // Verify all 3 packages at both OptLevel::Zero and OptLevel::Two.
        for opt in [OptLevel::Zero, OptLevel::Two] {
            for (label, root) in [("core", pkg_c), ("lib", pkg_b), ("app", app)] {
                let module = lower_package_to_bcu(&db, root, opt)
                    .unwrap_or_else(|e| panic!("lowering `{label}` at {opt:?} failed: {e}"));
                // At O2, `testing.TestCollector.register_test_at` inlines
                // string literals like `"::"` into `$init_test_logic`, so only
                // O0 is guaranteed sigil-free even inside quoted string constants.
                let strict_even_inside_strings = opt == OptLevel::Zero;
                verify_bcu_module(
                    &db,
                    root,
                    &format!("{label}@{opt:?}"),
                    &module,
                    strict_even_inside_strings,
                );

                if label == "app" {
                    // Spot-check rich metadata carried into `BcuModule`.
                    assert!(!module.files.is_empty());
                    assert!(module.init_func.is_some(), "app has globals -> needs $init");
                    assert!(
                        module.global_init_order.len() >= 2,
                        "expected BASE_COUNT, DERIVED_COUNT, and test globals"
                    );
                    assert!(
                        !module.impl_rules.is_empty(),
                        "expected local implements rules"
                    );

                    // Verify Resource class metadata (`@description`, `@alias`, `@json.rename`, `@trace.redact`, `cleanup`).
                    let resource = module
                        .type_defs
                        .locals()
                        .iter()
                        .find(|t| t.name.as_str() == "Resource")
                        .expect("Resource local type");
                    let LocalTypeDecl::Class(class) = &resource.decl else {
                        panic!("Resource should be a class");
                    };
                    assert_eq!(class.generic_param_count, 1);
                    assert!(class.cleanup.is_some(), "Resource has cleanup finalizer");
                    assert_eq!(class.fields[0].description.as_deref(), Some("Numeric ID"));
                    assert_eq!(class.fields[0].alias.as_deref(), Some("resource_id"));
                    assert_eq!(class.fields[0].json_rename.as_deref(), Some("resourceId"));
                    assert!(class.fields[1].redact, "secret has @trace.redact");

                    // Verify Status enum metadata.
                    let status = module
                        .type_defs
                        .locals()
                        .iter()
                        .find(|t| t.name.as_str() == "Status")
                        .expect("Status local type");
                    let LocalTypeDecl::Enum(enm) = &status.decl else {
                        panic!("Status should be an enum");
                    };
                    assert_eq!(enm.variants.len(), 3);
                    assert_eq!(
                        enm.variants[0].description.as_deref(),
                        Some("Currently active")
                    );
                    assert_eq!(enm.variants[0].alias.as_deref(), Some("active"));
                    assert!(enm.variants[1].skip);

                    // Verify JsonNode recursive type alias survived.
                    let json_node = module
                        .type_defs
                        .locals()
                        .iter()
                        .find(|t| t.name.as_str() == "JsonNode")
                        .expect("JsonNode recursive alias");
                    assert!(matches!(
                        json_node.decl,
                        LocalTypeDecl::RecursiveTypeAlias { .. }
                    ));

                    // Verify Printable interface has default method `fmt_loud`.
                    let printable = module
                        .type_defs
                        .locals()
                        .iter()
                        .find(|t| t.name.as_str() == "Printable")
                        .expect("Printable interface");
                    let LocalTypeDecl::Interface(iface) = &printable.decl else {
                        panic!("Printable should be an interface");
                    };
                    assert_eq!(iface.fields.len(), 1);
                    let fmt_loud = iface
                        .methods
                        .iter()
                        .find(|m| m.name.as_str() == "fmt_loud")
                        .expect("fmt_loud method");
                    assert!(fmt_loud.default.is_some());

                    // Verify transitive dependency (`core` via `lib`) is recorded.
                    assert!(
                        module
                            .dependencies
                            .iter()
                            .any(|loc| matches!(loc, Locator::Transitive { .. })),
                        "expected transitive locator to core via lib at {opt:?}: {:?}",
                        module.dependencies
                    );

                    // Verify O2 cross-package inlining populates `inline_scopes` cleanly.
                    if opt == OptLevel::Two {
                        let run_all_fn = module
                            .funcs
                            .locals()
                            .iter()
                            .find(|f| {
                                matches!(&f.key, FuncKey::Free(wn) if wn.name().as_str() == "run_all")
                            })
                            .expect("run_all local func");
                        assert!(
                            !run_all_fn.body.inline_scopes.is_empty(),
                            "expected O2 inlining to populate inline_scopes on run_all"
                        );
                    }
                }
            }
        }
    }
}
