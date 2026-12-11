//! Reverse resolver (`BcuResolver`) from a finalized [`BcuModule`]'s flat `u32`
//! IDs back to Salsa/HIR/TIR database identities.

use std::cell::{OnceCell, RefCell};

use baml_base::{Name, SourceFile, SourceRoot, Span};
use baml_bcu::{
    BcuFileId, BcuModule, BcuSpan, FuncId, FuncKey, GlobalId, TableEntry, TypeDefId, mir as bcu_mir,
};
use baml_compiler2_hir::{
    contributions::Definition,
    item_data::{
        class_data, file_functions, file_impls, file_lets, function_data, impl_block_data,
        interface_data, let_data, method_owner,
    },
    loc::{DeclRef, ImplLoc},
    package::{
        edge_table, is_served_from_interface, lang_roots, package_functions, package_items,
        visible_packages,
    },
};
use baml_compiler2_hir_ty::{
    extern_loc::{
        GlobalRef as HirGlobalRef, ImplIdentity, exported_impl_identity, extern_class_method,
        extern_impl_block, extern_impl_method, extern_interface_method, mounted_let_named,
    },
    lower::qualify_def,
    package_interface::{interface_digest, package_interface},
};
use baml_type::{
    DeclName, WireName,
    wire::{DepSlot, Digest, Locator},
};
use rustc_hash::{FxBuildHasher, FxHashMap};

use super::{
    BcuLookup, DeclBound, DeclImplKey, ResolvedFunc, decl_impl_key_for_source_block,
    decl_impl_key_from_identity, relative_source_path,
};

/// Error returned when binding a [`BcuModule`]'s dependency table against a
/// database fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BcuResolveError {
    MissingPrelude(baml_base::LangPackage),
    MissingEdge { from: String, edge: Name },
    MissingTransitiveDependency { slot: u32, digest: Digest },
    AmbiguousTransitiveDependency { slot: u32, digest: Digest },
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
            Self::MissingTransitiveDependency { slot, digest } => write!(
                f,
                "transitive dependency slot {slot} with digest {digest:02x?} not found in dependency closure"
            ),
            Self::AmbiguousTransitiveDependency { slot, digest } => write!(
                f,
                "transitive dependency slot {slot} with digest {digest:02x?} is ambiguous across multiple reachable packages"
            ),
        }
    }
}

impl std::error::Error for BcuResolveError {}

#[salsa::tracked(returns(ref))]
fn source_impl_index(db: &dyn crate::Db, root: SourceRoot) -> FxHashMap<DeclImplKey, ImplLoc<'_>> {
    let mut map = FxHashMap::default();
    for &file in root.files(db) {
        for &block in file_impls(db, file) {
            if let Some(key) = decl_impl_key_for_source_block(db, block) {
                map.insert(key, block);
            }
        }
    }
    map
}

#[salsa::tracked(returns(ref))]
fn extern_impl_index(db: &dyn crate::Db, root: SourceRoot) -> FxHashMap<DeclImplKey, ImplIdentity> {
    let iface = package_interface(db, root);
    let mut map = FxHashMap::with_capacity_and_hasher(iface.impls.len(), FxBuildHasher);
    for row in &iface.impls {
        let identity = exported_impl_identity(row);
        let key = decl_impl_key_from_identity(db, root, &identity);
        map.insert(key, identity);
    }
    map
}

/// Resolve a top-level global [`DeclName`] back to its [`HirGlobalRef`].
pub(super) fn resolve_global_by_decl<'db>(
    db: &'db dyn crate::Db,
    decl: &DeclName,
) -> Option<HirGlobalRef<'db>> {
    let target_root = decl.root();
    if is_served_from_interface(db, target_root) {
        return mounted_let_named(db, target_root, decl.namespace(), decl.name())
            .map(DeclRef::External);
    }
    if let Some(Definition::Let(let_loc)) =
        package_items(db, target_root).lookup_value(decl.namespace(), decl.name())
    {
        return Some(DeclRef::Source(let_loc));
    }
    for &file in target_root.files(db) {
        for &binding in file_lets(db, file) {
            let head = qualify_def(db, Definition::Let(binding), &let_data(db, binding).name);
            if head == *decl {
                return Some(DeclRef::Source(binding));
            }
        }
    }
    None
}

fn try_resolve_template_with<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    ty: &bcu_mir::TyTemplate,
) -> Option<baml_type::TyTemplate<DeclName>> {
    let mut missing = false;
    let mapped = ty.map_heads(&mut |id: &TypeDefId| {
        lookup.resolve_type_def(*id).unwrap_or_else(|| {
            missing = true;
            DeclName::in_root(lookup.root(), Vec::new(), Name::new("<unresolved>"))
        })
    });
    (!missing).then_some(mapped)
}

fn resolve_bound_with<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    bound: &bcu_mir::RuntimeInterfaceBound,
) -> Option<DeclBound> {
    Some(DeclBound {
        interface: lookup.resolve_type_def(bound.interface)?,
        args: bound
            .args
            .iter()
            .map(|a| try_resolve_template_with(lookup, a))
            .collect::<Option<Vec<_>>>()?,
        assoc: bound
            .assoc
            .iter()
            .map(|(n, t)| Some((n.clone(), try_resolve_template_with(lookup, t)?)))
            .collect::<Option<Vec<_>>>()?,
    })
}

fn resolve_impl_key_with<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    key: &bcu_mir::ImplKey,
) -> Option<DeclImplKey> {
    Some(DeclImplKey {
        interface: lookup.resolve_type_def(key.interface)?,
        for_ty_pattern: try_resolve_template_with(lookup, &key.for_ty_pattern)?,
        interface_args: key
            .interface_args
            .iter()
            .map(|a| try_resolve_template_with(lookup, a))
            .collect::<Option<Vec<_>>>()?,
        generic_param_bounds: key
            .generic_param_bounds
            .iter()
            .map(|bounds| {
                bounds
                    .iter()
                    .map(|b| resolve_bound_with(lookup, b))
                    .collect::<Option<Vec<_>>>()
            })
            .collect::<Option<Vec<_>>>()?,
    })
}

/// Resolve a [`FuncKey`] to its [`ResolvedFunc`] using any [`BcuLookup`] and
/// dependency-slot resolver.
pub(super) fn resolve_func_key_with<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    resolve_slot: impl Fn(DepSlot) -> Option<SourceRoot>,
    key: &FuncKey,
) -> Option<ResolvedFunc<'db>> {
    let db = lookup.db();
    match key {
        FuncKey::Free(wn) => {
            let target_root = resolve_slot(wn.slot())?;
            let decl = DeclName::in_root(target_root, wn.namespace().clone(), wn.name().clone());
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
        FuncKey::Method { class, name } => match lookup.resolve_class(*class)? {
            DeclRef::Source(class_loc) => class_data(db, class_loc)
                .methods
                .iter()
                .copied()
                .find(|&m| function_data(db, m).name == *name)
                .map(|m| ResolvedFunc::Function(DeclRef::Source(m))),
            DeclRef::External(ext_class) => extern_class_method(db, ext_class.head(db), name)
                .map(|ext| ResolvedFunc::Function(DeclRef::External(ext))),
        },
        FuncKey::InterfaceDefault { interface, name } => match lookup
            .resolve_interface(*interface)?
        {
            DeclRef::Source(iface_loc) => interface_data(db, iface_loc)
                .methods
                .iter()
                .copied()
                .find(|&m| function_data(db, m).name == *name)
                .map(|m| ResolvedFunc::Function(DeclRef::Source(m))),
            DeclRef::External(ext_iface) => extern_interface_method(db, ext_iface.head(db), name)
                .map(|ext| ResolvedFunc::Function(DeclRef::External(ext))),
        },
        FuncKey::ImplMethod {
            slot,
            impl_key,
            name,
        } => {
            let target_root = resolve_slot(*slot)?;
            let target_key = resolve_impl_key_with(lookup, impl_key)?;
            if is_served_from_interface(db, target_root) {
                let identity = extern_impl_index(db, target_root).get(&target_key)?;
                let block = extern_impl_block(db, target_root, identity.clone())?;
                return extern_impl_method(db, block, name)
                    .map(|ext| ResolvedFunc::Function(DeclRef::External(ext)));
            }
            let &block = source_impl_index(db, target_root).get(&target_key)?;
            impl_block_data(db, block)
                .methods
                .iter()
                .copied()
                .find(|&m| function_data(db, m).name == *name)
                .map(|m| ResolvedFunc::Function(DeclRef::Source(m)))
        }
        FuncKey::GlobalInit(global_id) => {
            let global = lookup.resolve_global(*global_id)?;
            Some(ResolvedFunc::GlobalInit(global))
        }
        FuncKey::PackageInit => Some(ResolvedFunc::PackageInit(lookup.root())),
        FuncKey::TestInit => Some(ResolvedFunc::TestInit(lookup.root())),
    }
}

/// Reverse resolver from a [`BcuModule`]'s flat `u32` IDs back to Salsa/HIR/TIR
/// database identities (`SourceRoot`, `SourceFile`, `Span`, `DeclName`,
/// `ClassRef`, `EnumRef`, `InterfaceRef`, `AliasRef`, `GlobalRef`, `FunctionRef`).
///
/// File tables, reverse type indices, and resolved `FuncId` entries are
/// populated lazily on first use so constructing a resolver is $O(|\text{deps}|)$.
pub struct BcuResolver<'a, 'db> {
    db: &'db dyn crate::Db,
    root: SourceRoot,
    module: &'a BcuModule,
    /// `slot_roots[slot.0 as usize]` = `SourceRoot` bound to `slot`.
    pub(super) slot_roots: Vec<SourceRoot>,
    /// Lazily populated `files[bcu_file_id.as_usize()]` = matching `SourceFile`.
    files: OnceCell<Vec<Option<SourceFile>>>,
    /// Lazily populated reverse index `DeclName -> TypeDefId` for O(1) `find_type_def`.
    type_def_by_decl: OnceCell<FxHashMap<DeclName, TypeDefId>>,
    /// Memoized `FuncId -> Option<ResolvedFunc<'db>>`.
    func_cache: RefCell<FxHashMap<FuncId, Option<ResolvedFunc<'db>>>>,
}

impl<'a, 'db> BcuResolver<'a, 'db> {
    /// Bind every [`DepSlot`] of `module` against `db` rooted at `root`.
    ///
    /// File paths, reverse type indices, and function targets are resolved
    /// lazily on first access.
    pub fn new(
        db: &'db dyn crate::Db,
        root: SourceRoot,
        module: &'a BcuModule,
    ) -> Result<Self, BcuResolveError> {
        let lang = lang_roots(db);
        let mut slot_roots = Vec::with_capacity(module.dependencies.len() + 1);
        slot_roots.push(root); // DepSlot::SELF
        let mut transitive_by_digest: Option<FxHashMap<Digest, Option<SourceRoot>>> = None;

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
                Locator::Transitive { digest } => {
                    let index_map = transitive_by_digest.get_or_insert_with(|| {
                        baml_compiler2_hir_ty::package_interface::reachable_ordinary_by_digest(
                            db, root,
                        )
                    });
                    let slot = DepSlot::of_dependency_index(index).0;
                    match index_map.get(digest) {
                        Some(Some(target)) => *target,
                        Some(None) => {
                            return Err(BcuResolveError::AmbiguousTransitiveDependency {
                                slot,
                                digest: *digest,
                            });
                        }
                        None => {
                            return Err(BcuResolveError::MissingTransitiveDependency {
                                slot,
                                digest: *digest,
                            });
                        }
                    }
                }
            };
            slot_roots.push(bound);
        }

        Ok(Self {
            db,
            root,
            module,
            slot_roots,
            files: OnceCell::new(),
            type_def_by_decl: OnceCell::new(),
            func_cache: RefCell::new(FxHashMap::default()),
        })
    }

    fn files_table(&self) -> &[Option<SourceFile>] {
        self.files.get_or_init(|| {
            let db = self.db;
            let root_files = self.root.files(db);
            let mut own_path_to_file: FxHashMap<String, SourceFile> =
                FxHashMap::with_capacity_and_hasher(root_files.len(), FxBuildHasher);
            for &file in root_files {
                own_path_to_file.insert(relative_source_path(db, file), file);
            }

            let mut foreign_owner_by_file: FxHashMap<usize, SourceRoot> = FxHashMap::default();
            for &(fid, dep) in &self.module.foreign_file_owners {
                if let Some(&owner) = self.slot_roots.get(dep.0 as usize) {
                    foreign_owner_by_file.insert(fid.as_usize(), owner);
                }
            }
            let mut per_owner_files: FxHashMap<SourceRoot, FxHashMap<String, SourceFile>> =
                FxHashMap::default();

            // Own package files occupy the leading prefix `0..own_file_count`.
            // Foreign files with an explicit `foreign_file_owners` entry resolve
            // strictly inside their owning dependency root so two dependencies
            // sharing `main.baml` never collide.
            let own_file_count = root_files.len().min(self.module.files.len());
            let mut resolved: Vec<Option<SourceFile>> = Vec::with_capacity(self.module.files.len());
            for (idx, rel) in self.module.files.iter().enumerate() {
                if let Some(&owner) = foreign_owner_by_file.get(&idx) {
                    let owner_map = per_owner_files.entry(owner).or_insert_with(|| {
                        owner
                            .files(db)
                            .iter()
                            .map(|&f| (relative_source_path(db, f), f))
                            .collect()
                    });
                    resolved.push(owner_map.get(rel).copied());
                } else if idx < own_file_count {
                    resolved.push(own_path_to_file.get(rel).copied());
                } else {
                    resolved.push(None);
                }
            }

            // Fallback for unowned foreign slots (e.g., synthetic fixtures without
            // `foreign_file_owners`).
            if resolved.iter().any(Option::is_none) {
                let mut foreign_path_to_file: FxHashMap<String, SourceFile> = FxHashMap::default();
                for &dep_root in &self.slot_roots[1..] {
                    if dep_root == self.root {
                        continue;
                    }
                    for &file in dep_root.files(db) {
                        foreign_path_to_file
                            .entry(relative_source_path(db, file))
                            .or_insert(file);
                    }
                }
                for &pkg_root in visible_packages(db, self.root) {
                    if pkg_root == self.root {
                        continue;
                    }
                    for &file in pkg_root.files(db) {
                        foreign_path_to_file
                            .entry(relative_source_path(db, file))
                            .or_insert(file);
                    }
                }

                let resolve_foreign = |rel: &str| -> Option<SourceFile> {
                    foreign_path_to_file.get(rel).copied().or_else(|| {
                        db.source_roots()
                            .roots(db)
                            .iter()
                            .filter(|&&r| r != self.root)
                            .flat_map(|&r| r.files(db).iter().copied())
                            .find(|&f| relative_source_path(db, f) == rel)
                    })
                };

                for (idx, (slot, rel)) in resolved.iter_mut().zip(&self.module.files).enumerate() {
                    if slot.is_none() && !foreign_owner_by_file.contains_key(&idx) {
                        *slot = resolve_foreign(rel);
                    }
                }
            }

            resolved
        })
    }

    fn type_def_index(&self) -> &FxHashMap<DeclName, TypeDefId> {
        self.type_def_by_decl.get_or_init(|| {
            let mut map =
                FxHashMap::with_capacity_and_hasher(self.module.type_defs.len(), FxBuildHasher);
            for (id, local) in self.module.type_defs.iter_locals() {
                map.insert(
                    DeclName::in_root(self.root, local.namespace.clone(), local.name.clone()),
                    id,
                );
            }
            for (id, import_ref) in self.module.type_defs.iter_imports() {
                let wn = import_ref.wire_name();
                if let Some(&dep_root) = self.slot_roots.get(wn.slot().0 as usize) {
                    map.insert(
                        DeclName::in_root(dep_root, wn.namespace().clone(), wn.name().clone()),
                        id,
                    );
                }
            }
            map
        })
    }

    /// Borrow the underlying [`BcuModule`].
    pub fn module(&self) -> &'a BcuModule {
        self.module
    }

    /// Resolve a [`DepSlot`] to its bound [`SourceRoot`].
    pub fn resolve_slot(&self, slot: DepSlot) -> Option<SourceRoot> {
        self.slot_roots.get(slot.0 as usize).copied()
    }

    /// The bound [`SourceRoot`]s for `module.dependencies` in declaration order
    /// (slots `1..=dependencies.len()`, excluding `DepSlot::SELF`).
    pub fn dependency_roots(&self) -> &[SourceRoot] {
        &self.slot_roots[1..]
    }

    /// Resolve a [`BcuFileId`] back to its [`SourceFile`].
    pub fn resolve_file(&self, file: BcuFileId) -> Option<SourceFile> {
        self.files_table().get(file.as_usize()).copied().flatten()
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

    /// Resolve a [`GlobalId`] to its [`HirGlobalRef`].
    pub fn resolve_global(&self, id: GlobalId) -> Option<HirGlobalRef<'db>> {
        let decl = self.resolve_global_name(id)?;
        resolve_global_by_decl(self.db, &decl)
    }

    /// Resolve a [`FuncId`] to its [`ResolvedFunc`] (memoized per `FuncId`).
    pub fn resolve_func(&self, id: FuncId) -> Option<ResolvedFunc<'db>> {
        if let Some(&cached) = self.func_cache.borrow().get(&id) {
            return cached;
        }
        let resolved = self.resolve_func_uncached(id);
        self.func_cache.borrow_mut().insert(id, resolved);
        resolved
    }

    fn resolve_func_uncached(&self, id: FuncId) -> Option<ResolvedFunc<'db>> {
        match self.module.funcs.get(id)? {
            TableEntry::Local(local) => {
                // O(1) positional fast path for local funcs when the module
                // matches the current package interface in `db`.
                if self.module.meta_digest == interface_digest(self.db, self.root) {
                    let idx = id.as_usize();
                    match &local.key {
                        FuncKey::PackageInit => {
                            return Some(ResolvedFunc::PackageInit(self.root));
                        }
                        FuncKey::TestInit => {
                            return Some(ResolvedFunc::TestInit(self.root));
                        }
                        FuncKey::GlobalInit(_) => {
                            let base = package_functions(self.db, self.root).len();
                            if idx >= base {
                                let init_plan =
                                    baml_compiler2_hir_ty::globals::package_global_init_plan(
                                        self.db, self.root,
                                    );
                                if let Some(&binding) = init_plan.order.get(idx - base) {
                                    return Some(ResolvedFunc::GlobalInit(DeclRef::Source(
                                        binding,
                                    )));
                                }
                            }
                        }
                        FuncKey::Free(_)
                        | FuncKey::Method { .. }
                        | FuncKey::InterfaceDefault { .. }
                        | FuncKey::ImplMethod { .. } => {
                            if let Some(&loc) = package_functions(self.db, self.root).get(idx) {
                                return Some(ResolvedFunc::Function(DeclRef::Source(loc)));
                            }
                        }
                    }
                }
                self.resolve_func_key(&local.key)
            }
            TableEntry::Import(key) => self.resolve_func_key(key),
        }
    }

    /// Resolve a [`FuncKey`] to its [`ResolvedFunc`].
    pub fn resolve_func_key(&self, key: &FuncKey) -> Option<ResolvedFunc<'db>> {
        resolve_func_key_with(self, |slot| self.resolve_slot(slot), key)
    }

    // ── Fallible type reverse-mapping helpers ───────────────────────────────

    pub fn try_resolve_runtime_ty(
        &self,
        ty: &bcu_mir::RuntimeTy,
    ) -> Option<baml_type::RuntimeTy<DeclName>> {
        let mut missing = false;
        let mapped = ty.map_heads(&mut |id: &TypeDefId| {
            self.resolve_type_def(*id).unwrap_or_else(|| {
                missing = true;
                DeclName::in_root(self.root, Vec::new(), Name::new("<unresolved>"))
            })
        });
        (!missing).then_some(mapped)
    }

    pub fn try_resolve_realized_ty(
        &self,
        ty: &bcu_mir::RealizedTy,
    ) -> Option<baml_type::RealizedTy<DeclName>> {
        let mut missing = false;
        let mapped = ty.map_heads(&mut |id: &TypeDefId| {
            self.resolve_type_def(*id).unwrap_or_else(|| {
                missing = true;
                DeclName::in_root(self.root, Vec::new(), Name::new("<unresolved>"))
            })
        });
        (!missing).then_some(mapped)
    }

    pub fn try_resolve_template(
        &self,
        ty: &bcu_mir::TyTemplate,
    ) -> Option<baml_type::TyTemplate<DeclName>> {
        let mut missing = false;
        let mapped = ty.map_heads(&mut |id: &TypeDefId| {
            self.resolve_type_def(*id).unwrap_or_else(|| {
                missing = true;
                DeclName::in_root(self.root, Vec::new(), Name::new("<unresolved>"))
            })
        });
        (!missing).then_some(mapped)
    }

    pub fn try_resolve_template_interface(
        &self,
        iface: &bcu_mir::TyTemplateInterface,
    ) -> Option<baml_type::TyTemplateInterface<DeclName>> {
        let mut missing = false;
        let mapped = iface.map_heads(&mut |id: &TypeDefId| {
            self.resolve_type_def(*id).unwrap_or_else(|| {
                missing = true;
                DeclName::in_root(self.root, Vec::new(), Name::new("<unresolved>"))
            })
        });
        (!missing).then_some(mapped)
    }
}

impl<'db> BcuLookup<'db> for BcuResolver<'_, 'db> {
    fn db(&self) -> &'db dyn crate::Db {
        self.db
    }

    fn root(&self) -> SourceRoot {
        self.root
    }

    fn resolve_type_def(&self, id: TypeDefId) -> Option<DeclName> {
        BcuResolver::resolve_type_def(self, id)
    }

    fn find_type_def(&self, decl: &DeclName) -> Option<TypeDefId> {
        self.type_def_index().get(decl).copied()
    }

    fn resolve_global_name(&self, id: GlobalId) -> Option<DeclName> {
        BcuResolver::resolve_global_name(self, id)
    }

    fn resolve_global(&self, id: GlobalId) -> Option<HirGlobalRef<'db>> {
        BcuResolver::resolve_global(self, id)
    }

    fn resolve_func(&self, id: FuncId) -> Option<ResolvedFunc<'db>> {
        BcuResolver::resolve_func(self, id)
    }

    fn resolve_file(&self, file: BcuFileId) -> Option<SourceFile> {
        BcuResolver::resolve_file(self, file)
    }

    fn resolve_span(&self, span: BcuSpan) -> Option<Span> {
        BcuResolver::resolve_span(self, span)
    }
}
