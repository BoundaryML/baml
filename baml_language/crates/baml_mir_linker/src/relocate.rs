//! Phase 1 prefix sums + canonical export maps, and Phase 2 parallel relocation
//! into a global-ID-addressed [`LinkedMirProgram`].

use std::ops::Range;

use baml_base::Name;
use baml_bcu::{
    BcuFileId, FuncId, FuncKey, GlobalId, Id, LocalFunc, LocalGlobal, LocalTypeDef, SymbolTable,
    TypeDefId, WellKnownType, WireRef,
    mir::{
        FuncUse, GlobalUse, ImplKey, ImplRule, MirVisitorMut, RuntimeInterfaceBound, TyTemplate,
    },
};
use baml_type::{
    WireName,
    wire::{DepSlot, Digest},
};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    dynamic::extern_func,
    types::{
        LinkedFile, LinkedMirProgram, LinkedPackage, MirLinkError, MirPackageInput, PackageIdx,
    },
};

/// Prefix-sum global ID ranges for one package.
#[derive(Clone, Debug, Default)]
struct PackageLayout {
    files: Range<u32>,
    type_defs: Range<u32>,
    globals: Range<u32>,
    funcs: Range<u32>,
}

struct RelocatedPackage {
    linked: LinkedPackage,
    files: Vec<LinkedFile>,
    type_defs: Vec<(PackageIdx, LocalTypeDef)>,
    globals: Vec<(PackageIdx, LocalGlobal)>,
    funcs: Vec<(PackageIdx, LocalFunc)>,
    impl_rules: Vec<(PackageIdx, ImplRule)>,
    well_known_types: Vec<(WellKnownType, TypeDefId)>,
}

/// Canonical export key of a type or global: owning package, namespace, name.
type ExportKey = (PackageIdx, Vec<Name>, Name);

/// One package after binding, layout and type/global import resolution:
/// everything relocation needs except the func export map.
struct ResolvedPackage<'a, 'm> {
    pkg: PackageIdx,
    input: &'a MirPackageInput<'m>,
    meta_digest: Digest,
    bound: &'a [PackageIdx],
    layout: PackageLayout,
    type_map: Vec<TypeDefId>,
    global_map: Vec<GlobalId>,
    /// What other packages import from this one and its module lacks, already
    /// relocated, by [`Relocator::lookup_key`]. Their ids follow its own
    /// functions'.
    externs: Vec<(FuncKey, LocalFunc)>,
}

impl ResolvedPackage<'_, '_> {
    /// Relocates out of this package. A function key holds neither files nor
    /// function ids, so both maps may be empty to relocate only keys.
    fn relocator<'b>(&'b self, files: &'b [BcuFileId], funcs: &'b [FuncId]) -> Relocator<'b> {
        Relocator {
            bound: self.bound,
            files,
            types: &self.type_map,
            globals: &self.global_map,
            funcs,
        }
    }
}

/// Run Phase 1 prefix sums + export resolution and Phase 2 parallel relocation.
pub(crate) fn link_and_relocate(
    inputs: &[MirPackageInput<'_>],
    root_package: PackageIdx,
    meta_digests: &[Digest],
    bound_deps: &[Vec<PackageIdx>],
    init_order: Vec<PackageIdx>,
    has_stub_packages: bool,
) -> Result<LinkedMirProgram, MirLinkError> {
    // 1. Prefix sums over files, local type_defs, local globals, local funcs.
    let layouts = compute_prefix_sums(inputs)?;
    // The last package's ranges end at the totals.
    let total = layouts.last().cloned().unwrap_or_default();

    // 2. Build read-only type & global canonical export maps.
    let mut type_exports = FxHashMap::default();
    let mut global_exports = FxHashMap::default();
    for ((pkg_idx, input), layout) in inputs.iter().enumerate().zip(&layouts) {
        let pkg = PackageIdx::of(pkg_idx);
        insert_exports(
            &mut type_exports,
            pkg,
            input,
            "type",
            &input.module.type_defs,
            layout.type_defs.start,
            |t| (&t.namespace, &t.name),
        )?;
        insert_exports(
            &mut global_exports,
            pkg,
            input,
            "global",
            &input.module.globals,
            layout.globals.start,
            |g| (&g.namespace, &g.name),
        )?;
    }

    // 3. Resolve every package's `type_map` and `global_map` (trivially parallel),
    //    checking results in `PackageIdx` order for deterministic error reporting.
    let resolved_results: Vec<Result<ResolvedPackage<'_, '_>, MirLinkError>> = inputs
        .par_iter()
        .zip(layouts)
        .enumerate()
        .map(|(pkg_idx, (input, layout))| {
            let bound = &bound_deps[pkg_idx][..];
            let type_map = resolve_map(
                inputs,
                input,
                &input.module.type_defs,
                layout.type_defs.start,
                bound,
                &type_exports,
                |package, target_pkg, path| MirLinkError::UnresolvedTypeImport {
                    package,
                    target_pkg,
                    path,
                },
            )?;
            let global_map = resolve_map(
                inputs,
                input,
                &input.module.globals,
                layout.globals.start,
                bound,
                &global_exports,
                |package, target_pkg, path| MirLinkError::UnresolvedGlobalImport {
                    package,
                    target_pkg,
                    path,
                },
            )?;
            Ok(ResolvedPackage {
                pkg: PackageIdx::of(pkg_idx),
                input,
                meta_digest: meta_digests[pkg_idx],
                bound,
                layout,
                type_map,
                global_map,
                externs: Vec::new(),
            })
        })
        .collect();
    let mut resolved: Vec<ResolvedPackage<'_, '_>> = resolved_results
        .into_iter()
        .collect::<Result<Vec<_>, MirLinkError>>()?;
    if has_stub_packages {
        add_externs(&mut resolved, &type_exports, root_package)?;
    }

    // 4. Populate `func_exports` using global `TypeDefId`s / `GlobalId`s.
    let func_exports = build_func_exports(&resolved)?;

    // 5. Phase 2: 100% parallel per-package function import resolution & MIR relocation,
    //    checking results in `PackageIdx` order for deterministic error reporting.
    let relocated_results: Vec<Result<RelocatedPackage, MirLinkError>> = resolved
        .par_iter()
        .map(|package| relocate_package(package, &func_exports))
        .collect();
    let relocated: Vec<RelocatedPackage> = relocated_results
        .into_iter()
        .collect::<Result<Vec<_>, MirLinkError>>()?;

    // 6. Concatenate per-package vectors in deterministic `PackageIdx(0..N)` order.
    let mut packages = Vec::with_capacity(inputs.len());
    let mut files = Vec::with_capacity(total.files.end as usize);
    let mut type_defs = Vec::with_capacity(total.type_defs.end as usize);
    let mut globals = Vec::with_capacity(total.globals.end as usize);
    let mut funcs = Vec::with_capacity(total.funcs.end as usize);
    let total_impl_rules: usize = relocated.iter().map(|r| r.impl_rules.len()).sum();
    let mut impl_rules = Vec::with_capacity(total_impl_rules);
    let mut well_known_types = Vec::new();

    for part in relocated {
        packages.push(part.linked);
        files.extend(part.files);
        type_defs.extend(part.type_defs);
        globals.extend(part.globals);
        funcs.extend(part.funcs);
        impl_rules.extend(part.impl_rules);
        well_known_types.extend(part.well_known_types);
    }

    Ok(LinkedMirProgram {
        packages,
        init_order,
        root_package,
        files,
        type_defs,
        globals,
        funcs,
        impl_rules,
        well_known_types,
        has_stub_packages,
    })
}

fn add_u32(acc: &mut u32, len: usize, what: &str) -> Result<Range<u32>, MirLinkError> {
    let count = u32::try_from(len)
        .map_err(|_| MirLinkError::ValidationFailed(format!("{what} count exceeds u32::MAX")))?;
    let start = *acc;
    let end = start
        .checked_add(count)
        .ok_or_else(|| MirLinkError::ValidationFailed(format!("total {what} exceeds u32::MAX")))?;
    *acc = end;
    Ok(start..end)
}

fn compute_prefix_sums(inputs: &[MirPackageInput<'_>]) -> Result<Vec<PackageLayout>, MirLinkError> {
    let mut file_cursor = 0u32;
    let mut type_cursor = 0u32;
    let mut global_cursor = 0u32;
    let mut func_cursor = 0u32;
    let mut layouts = Vec::with_capacity(inputs.len());

    for input in inputs {
        let m = input.module;
        let files = add_u32(&mut file_cursor, m.files.len(), "files")?;
        let type_defs = add_u32(&mut type_cursor, m.type_defs.local_len(), "type_defs")?;
        let globals = add_u32(&mut global_cursor, m.globals.local_len(), "globals")?;
        let funcs = add_u32(&mut func_cursor, m.funcs.local_len(), "funcs")?;
        layouts.push(PackageLayout {
            files,
            type_defs,
            globals,
            funcs,
        });
    }

    Ok(layouts)
}

fn format_path(namespace: &[Name], name: &Name) -> String {
    if namespace.is_empty() {
        name.as_str().to_owned()
    } else {
        let mut out = String::new();
        for seg in namespace {
            out.push_str(seg.as_str());
            out.push('.');
        }
        out.push_str(name.as_str());
        out
    }
}

/// Export every local item of `table` under its canonical path.
fn insert_exports<K, L, I>(
    exports: &mut FxHashMap<ExportKey, Id<K>>,
    pkg: PackageIdx,
    input: &MirPackageInput<'_>,
    kind: &'static str,
    table: &SymbolTable<K, L, I>,
    base: u32,
    path_of: impl Fn(&L) -> (&Vec<Name>, &Name),
) -> Result<(), MirLinkError> {
    for (local_id, local) in table.iter_locals() {
        let (namespace, name) = path_of(local);
        let key = (pkg, namespace.clone(), name.clone());
        if exports
            .insert(key, Id::new(base + local_id.raw()))
            .is_some()
        {
            return Err(MirLinkError::DuplicateExport {
                package: input.display_name.clone(),
                kind,
                detail: format_path(namespace, name),
            });
        }
    }
    Ok(())
}

/// Map every slot of `table` (locals, then imports) to its global id.
fn resolve_map<K, L>(
    inputs: &[MirPackageInput<'_>],
    input: &MirPackageInput<'_>,
    table: &SymbolTable<K, L, WireRef<K>>,
    base: u32,
    bound: &[PackageIdx],
    exports: &FxHashMap<ExportKey, Id<K>>,
    unresolved: impl Fn(Name, Name, String) -> MirLinkError,
) -> Result<Vec<Id<K>>, MirLinkError> {
    let mut map = Vec::with_capacity(table.len());

    for idx in 0..table.local_len() {
        let local_u32 = u32::try_from(idx).expect("local_len fits u32");
        map.push(Id::new(base + local_u32));
    }

    for import in table.imports() {
        let wire = import.wire_name();
        let target_pkg = bound[wire.slot().0 as usize];
        let lookup = (target_pkg, wire.namespace().clone(), wire.name().clone());
        let global_id = exports.get(&lookup).copied().ok_or_else(|| {
            unresolved(
                input.display_name.clone(),
                inputs[target_pkg.as_usize()].display_name.clone(),
                format_path(wire.namespace(), wire.name()),
            )
        })?;
        map.push(global_id);
    }

    Ok(map)
}

/// Recursively canonicalize a [`TyTemplate`] in global `TypeDefId` space:
/// sort union members and sort interface associated-type bindings by `Name`.
fn canonicalize_template(tmpl: &mut TyTemplate) {
    *tmpl = tmpl.map_children(&mut |child| {
        let mut child = child.clone();
        canonicalize_template(&mut child);
        child
    });
    match tmpl {
        TyTemplate::Union(members) => members.sort(),
        TyTemplate::Interface(_, _, assoc) => sort_by_name(assoc),
        TyTemplate::AssociatedTypeProjection { interface, .. } => {
            sort_by_name(&mut interface.associated_types);
        }
        _ => {}
    }
}

/// Sort associated-type bindings, whose names are distinct, by name.
fn sort_by_name(assoc: &mut [(Name, TyTemplate)]) {
    assoc.sort_by(|(a, _), (b, _)| a.cmp(b));
}

fn canonicalize_bound(bound: &mut RuntimeInterfaceBound) {
    for arg in &mut bound.args {
        canonicalize_template(arg);
    }
    for (_, ty) in &mut bound.assoc {
        canonicalize_template(ty);
    }
    sort_by_name(&mut bound.assoc);
}

/// Canonicalize an [`ImplKey`] whose type ids are in global space: recursively
/// sort `TyTemplate::Union` members, sort `bound.assoc` by `Name`, and sort
/// each generic parameter's bound conjunction.
fn canonicalize_relocated_impl_key(key: &mut ImplKey) {
    canonicalize_template(&mut key.for_ty_pattern);
    for arg in &mut key.interface_args {
        canonicalize_template(arg);
    }
    canonicalize_param_bounds(&mut key.generic_param_bounds);
}

/// Canonicalize each generic parameter's bounds and sort its conjunction.
fn canonicalize_param_bounds(param_bounds: &mut [Vec<RuntimeInterfaceBound>]) {
    for bounds in param_bounds {
        for bound in bounds.iter_mut() {
            canonicalize_bound(bound);
        }
        bounds.sort();
    }
}

/// Canonicalize a relocated [`ImplRule`]: the pattern and interface args
/// like [`canonicalize_relocated_impl_key`], plus `interface_assoc` sorted by name.
fn canonicalize_relocated_impl_rule(rule: &mut ImplRule) {
    canonicalize_template(&mut rule.for_ty_pattern);
    canonicalize_param_bounds(&mut rule.generic_param_bounds);
    for arg in &mut rule.interface_args {
        canonicalize_template(arg);
    }
    for (_, ty) in &mut rule.interface_assoc {
        canonicalize_template(ty);
    }
    sort_by_name(&mut rule.interface_assoc);
}

/// Give the mounted packages of a dynamic link, which come without code, the
/// functions that `root` imports from them. One that no package offers is left
/// to fail as an unresolved import.
fn add_externs(
    packages: &mut [ResolvedPackage<'_, '_>],
    type_exports: &FxHashMap<ExportKey, TypeDefId>,
    root: PackageIdx,
) -> Result<(), MirLinkError> {
    let mut externs: Vec<Vec<(FuncKey, LocalFunc)>> = vec![Vec::new(); packages.len()];
    let mut seen = FxHashSet::default();
    let importer = &packages[root.as_usize()];
    let relocator = importer.relocator(&[], &[]);
    let owner_of = |id: TypeDefId| {
        packages.partition_point(|package| package.layout.type_defs.end <= id.raw())
    };
    let path_of = |id: TypeDefId| {
        let owner = &packages[owner_of(id)];
        let local = (id.raw() - owner.layout.type_defs.start) as usize;
        let decl = &owner.input.module.type_defs.locals()[local];
        (&decl.namespace[..], &decl.name)
    };
    for import in importer.input.module.funcs.imports() {
        let key = relocator.lookup_key(import);
        let owner = match &key {
            FuncKey::Free(name) => name.slot().0 as usize,
            FuncKey::ImplMethod { slot, .. } => slot.0 as usize,
            FuncKey::Method { class, .. } => owner_of(*class),
            _ => continue,
        };
        let package = &packages[owner];
        let type_named = |name: &WireName| {
            let owner = *package.bound.get(name.slot().0 as usize)?;
            let path = (owner, name.namespace().clone(), name.name().clone());
            type_exports.get(&path).copied()
        };
        if package.pkg != root
            && !seen.contains(&key)
            && let Some(func) = extern_func(package.input.meta, &key, path_of, type_named)
        {
            seen.insert(key.clone());
            externs[owner].push((key, func));
        }
    }

    let mut cursor = 0;
    for (package, externs) in packages.iter_mut().zip(externs) {
        let count = package.input.module.funcs.local_len() + externs.len();
        package.layout.funcs = add_u32(&mut cursor, count, "funcs")?;
        package.externs = externs;
    }
    Ok(())
}

/// Every function of the link another package may import, by its
/// [`Relocator::lookup_key`].
fn build_func_exports(
    packages: &[ResolvedPackage<'_, '_>],
) -> Result<FxHashMap<FuncKey, FuncId>, MirLinkError> {
    let mut func_exports = FxHashMap::default();

    for package in packages {
        let relocator = package.relocator(&[], &[]);
        for (local_id, local_func) in package.input.module.funcs.iter_locals() {
            // Every package has its own, and none can be imported.
            if matches!(local_func.key, FuncKey::PackageInit | FuncKey::TestInit) {
                continue;
            }
            let global_id = FuncId::new(package.layout.funcs.start + local_id.raw());
            let key = relocator.lookup_key(&local_func.key);
            if let Some(first) = func_exports.insert(key, global_id) {
                return Err(MirLinkError::DuplicateExport {
                    package: package.input.display_name.clone(),
                    kind: "func",
                    detail: format!("{:?} (also {first:?})", local_func.key),
                });
            }
        }
        let first_extern =
            package.layout.funcs.end - u32::try_from(package.externs.len()).expect("fits u32");
        for (id, (key, _)) in (first_extern..).zip(&package.externs) {
            func_exports.insert(key.clone(), FuncId::new(id));
        }
    }

    Ok(func_exports)
}

fn relocate_package(
    package: &ResolvedPackage<'_, '_>,
    func_exports: &FxHashMap<FuncKey, FuncId>,
) -> Result<RelocatedPackage, MirLinkError> {
    let ResolvedPackage {
        pkg,
        input,
        meta_digest,
        ref layout,
        ..
    } = *package;
    let m = input.module;

    // 1. Build `file_map` and `func_map`.
    let file_map: Vec<BcuFileId> = (0..m.files.len())
        .map(|i| BcuFileId::new(layout.files.start + u32::try_from(i).expect("fits u32")))
        .collect();

    let mut func_map = Vec::with_capacity(m.funcs.len());
    for i in 0..m.funcs.local_len() {
        func_map.push(FuncId::new(
            layout.funcs.start + u32::try_from(i).expect("fits u32"),
        ));
    }
    for import_key in m.funcs.imports() {
        let key = package.relocator(&[], &[]).lookup_key(import_key);
        let global_id =
            func_exports
                .get(&key)
                .copied()
                .ok_or_else(|| MirLinkError::UnresolvedFuncImport {
                    package: input.display_name.clone(),
                    detail: format!("{key:?}"),
                })?;
        func_map.push(global_id);
    }

    let ctx = package.relocator(&file_map, &func_map);

    // 2. Relocate all tables and metadata into global ID space.
    let files = m
        .files
        .iter()
        .zip(&m.file_line_starts)
        .map(|(path, line_starts)| LinkedFile {
            package: pkg,
            path: path.clone(),
            line_starts: line_starts.clone(),
        })
        .collect();
    let type_defs = m
        .type_defs
        .locals()
        .iter()
        .map(|td| (pkg, ctx.relocated(td, Relocator::visit_local_type_def)))
        .collect();
    let globals = m
        .globals
        .locals()
        .iter()
        .map(|g| (pkg, ctx.relocated(g, Relocator::visit_local_global)))
        .collect();
    let funcs = m
        .funcs
        .locals()
        .iter()
        .map(|f| (pkg, ctx.relocated(f, Relocator::visit_local_func)))
        .chain(package.externs.iter().map(|(_, f)| (pkg, f.clone())))
        .collect();
    let impl_rules = m
        .impl_rules
        .iter()
        .map(|r| (pkg, ctx.relocated(r, Relocator::visit_impl_rule)))
        .collect();

    let global_init_order = m
        .global_init_order
        .iter()
        .map(|&(f, g)| (ctx.func(f), ctx.global(g)))
        .collect();
    let init_func = m.init_func.map(|f| ctx.func(f));
    let test_init = m.test_init.map(|f| ctx.func(f));
    let well_known_types = m
        .well_known_types
        .iter()
        .map(|&(wk, tid)| (wk, ctx.type_def(tid)))
        .collect();

    let linked = LinkedPackage {
        idx: pkg,
        display_name: input.display_name.clone(),
        kind: input.kind,
        edges: input.edges.clone(),
        symbol_suffix: input.symbol_suffix.clone(),
        rust_digest: input.rust_digest,
        claimed_version: input.module.claimed_version.clone(),
        meta_digest,
        module_digest: input.module.semantic_digest(),
        meta: input.meta.clone(),
        file_range: layout.files.clone(),
        type_def_range: layout.type_defs.clone(),
        global_range: layout.globals.clone(),
        func_range: layout.funcs.clone(),
        global_init_order,
        init_func,
        test_init,
    };

    Ok(RelocatedPackage {
        linked,
        files,
        type_defs,
        globals,
        funcs,
        impl_rules,
        well_known_types,
    })
}

/// Rewrites every package-local id (file, type, global, func) to its global
/// id. Relocation is pure id mapping, except that impl keys and impl rules are
/// canonicalized after their ids are mapped.
#[derive(Clone, Copy)]
struct Relocator<'a> {
    bound: &'a [PackageIdx],
    files: &'a [BcuFileId],
    types: &'a [TypeDefId],
    globals: &'a [GlobalId],
    funcs: &'a [FuncId],
}

impl Relocator<'_> {
    fn type_def(&self, id: TypeDefId) -> TypeDefId {
        self.types[id.as_usize()]
    }

    fn global(&self, id: GlobalId) -> GlobalId {
        self.globals[id.as_usize()]
    }

    fn func(&self, id: FuncId) -> FuncId {
        self.funcs[id.as_usize()]
    }

    fn slot(&self, slot: DepSlot) -> DepSlot {
        DepSlot(self.bound[slot.0 as usize].raw())
    }

    /// `key` as every package of the link spells it: its ids are global, and
    /// its [`DepSlot`] is the [`PackageIdx`] of the package it names. Only for
    /// matching imports to exports; a relocated function keeps its own slots.
    fn lookup_key(&self, key: &FuncKey) -> FuncKey {
        let mut key = self.relocated(key, Self::visit_func_key);
        let mut named = &mut key;
        while let FuncKey::FunctionTagThunk { function, .. } = named {
            named = function;
        }
        match named {
            FuncKey::Free(name) => *name = name.map_key(|slot| self.slot(*slot)),
            FuncKey::ImplMethod { slot, .. } => *slot = self.slot(*slot),
            _ => {}
        }
        key
    }

    /// Clone `item` and relocate the copy with `walk`.
    fn relocated<T: Clone>(mut self, item: &T, walk: impl FnOnce(&mut Self, &mut T)) -> T {
        let mut item = item.clone();
        walk(&mut self, &mut item);
        item
    }
}

impl MirVisitorMut for Relocator<'_> {
    fn visit_type_def(&mut self, id: &mut TypeDefId) {
        *id = self.type_def(*id);
    }

    fn visit_func(&mut self, id: &mut FuncId, _use: FuncUse) {
        *id = self.func(*id);
    }

    fn visit_global(&mut self, id: &mut GlobalId, _use: GlobalUse) {
        *id = self.global(*id);
    }

    fn visit_file(&mut self, id: &mut BcuFileId) {
        *id = self.files[id.as_usize()];
    }

    fn visit_func_key(&mut self, key: &mut FuncKey) {
        self.super_func_key(key);
        if let FuncKey::ImplMethod { impl_key, .. } = key {
            canonicalize_relocated_impl_key(impl_key);
        }
    }

    fn visit_impl_rule(&mut self, rule: &mut ImplRule) {
        self.super_impl_rule(rule);
        canonicalize_relocated_impl_rule(rule);
    }

    fn visit_rvalue(&mut self, rvalue: &mut baml_bcu::mir::Rvalue) {
        if let baml_bcu::mir::Rvalue::PackageConst(slot) = rvalue {
            *slot = self.slot(*slot);
        }
        self.super_rvalue(rvalue);
    }
}
