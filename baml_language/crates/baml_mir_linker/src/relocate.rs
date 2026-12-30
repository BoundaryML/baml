//! Phase 1 prefix sums + canonical export maps, and Phase 2 parallel relocation
//! into a global-ID-addressed [`LinkedMirProgram`].

use std::{cmp::Ordering, ops::Range};

use baml_base::Name;
use baml_bcu::{
    BcuFileId, FuncId, FuncKey, GlobalId, Id, LocalFunc, LocalGlobal, LocalTypeDef, SymbolTable,
    TypeDefId, WellKnownType, WireRef,
    mir::{
        FuncUse, GlobalUse, ImplKey, ImplRule, MirVisitorMut, RuntimeInterfaceBound, TyTemplate,
        TyTemplateInterface,
    },
};
use baml_type::wire::Digest;
use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::types::{
    LinkedFile, LinkedMirProgram, LinkedPackage, MirLinkError, MirPackageInput, PackageIdx,
};

/// Global-ID-addressed canonical key for exported callables across all packages.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum CanonicalFuncKey {
    Free {
        pkg: PackageIdx,
        namespace: Vec<Name>,
        name: Name,
    },
    Method {
        class: TypeDefId,
        name: Name,
    },
    InterfaceDefault {
        interface: TypeDefId,
        name: Name,
    },
    DefaultImplMethod {
        interface: TypeDefId,
        name: Name,
    },
    ImplMethod {
        pkg: PackageIdx,
        impl_key: Box<ImplKey>,
        name: Name,
    },
    GlobalInit(GlobalId),
    PackageInit(PackageIdx),
    TestInit(PackageIdx),
    TagThunk {
        owner: TypeDefId,
        member: Option<u32>,
        index: u32,
    },
    FunctionTagThunk {
        function: Box<CanonicalFuncKey>,
        index: u32,
    },
}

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
}

/// Run Phase 1 prefix sums + export resolution and Phase 2 parallel relocation.
pub(crate) fn link_and_relocate(
    inputs: &[MirPackageInput<'_>],
    root_package: PackageIdx,
    meta_digests: &[Digest],
    bound_deps: &[Vec<PackageIdx>],
    init_order: Vec<PackageIdx>,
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
            })
        })
        .collect();
    let resolved: Vec<ResolvedPackage<'_, '_>> = resolved_results
        .into_iter()
        .collect::<Result<Vec<_>, MirLinkError>>()?;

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
        has_stub_packages: false,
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

fn template_discriminant(t: &TyTemplate) -> u8 {
    match t {
        TyTemplate::Int => 0,
        TyTemplate::Bigint => 1,
        TyTemplate::Float => 2,
        TyTemplate::String => 3,
        TyTemplate::Bool => 4,
        TyTemplate::Null => 5,
        TyTemplate::Uint8Array => 6,
        TyTemplate::Literal(..) => 7,
        TyTemplate::List(_) => 8,
        TyTemplate::Map { .. } => 9,
        TyTemplate::Union(_) => 10,
        TyTemplate::Tuple(_) => 11,
        TyTemplate::Class(..) => 12,
        TyTemplate::Interface(..) => 13,
        TyTemplate::Enum(_) => 14,
        TyTemplate::EnumVariant(..) => 15,
        TyTemplate::Function { .. } => 16,
        TyTemplate::Future(..) => 17,
        TyTemplate::Type => 19,
        TyTemplate::Resource => 20,
        TyTemplate::PromptAst => 21,
        TyTemplate::TypeAlias(_) => 22,
        TyTemplate::TypeArgRef(_) => 23,
        TyTemplate::AssociatedTypeProjection { .. } => 24,
        TyTemplate::Unknown => 25,
        TyTemplate::Never => 26,
    }
}

fn cmp_template_slice(a: &[TyTemplate], b: &[TyTemplate]) -> Ordering {
    for (x, y) in a.iter().zip(b.iter()) {
        let ord = cmp_template(x, y);
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

fn cmp_assoc_slice(a: &[(Name, TyTemplate)], b: &[(Name, TyTemplate)]) -> Ordering {
    for ((na, ta), (nb, tb)) in a.iter().zip(b.iter()) {
        let ord = na.cmp(nb).then_with(|| cmp_template(ta, tb));
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

fn cmp_template_interface(a: &TyTemplateInterface, b: &TyTemplateInterface) -> Ordering {
    a.name
        .cmp(&b.name)
        .then_with(|| cmp_template_slice(&a.generics, &b.generics))
        .then_with(|| cmp_assoc_slice(&a.associated_types, &b.associated_types))
}

/// Deterministic structural total ordering over [`TyTemplate`] in global
/// `TypeDefId` space (zero allocations).
fn cmp_template(a: &TyTemplate, b: &TyTemplate) -> Ordering {
    let ord = template_discriminant(a).cmp(&template_discriminant(b));
    if ord != Ordering::Equal {
        return ord;
    }
    match (a, b) {
        (TyTemplate::Literal(la, fa), TyTemplate::Literal(lb, fb)) => la.cmp(lb).then(fa.cmp(fb)),
        (TyTemplate::List(xa), TyTemplate::List(xb)) => cmp_template(xa, xb),
        (TyTemplate::Map { key: ka, value: va }, TyTemplate::Map { key: kb, value: vb }) => {
            cmp_template(ka, kb).then_with(|| cmp_template(va, vb))
        }
        (TyTemplate::Union(xa), TyTemplate::Union(xb))
        | (TyTemplate::Tuple(xa), TyTemplate::Tuple(xb)) => cmp_template_slice(xa, xb),
        (TyTemplate::Class(na, xa), TyTemplate::Class(nb, xb)) => {
            na.cmp(nb).then_with(|| cmp_template_slice(xa, xb))
        }
        (TyTemplate::Interface(na, xa, aa), TyTemplate::Interface(nb, xb, ab)) => na
            .cmp(nb)
            .then_with(|| cmp_template_slice(xa, xb))
            .then_with(|| cmp_assoc_slice(aa, ab)),
        (TyTemplate::Enum(na), TyTemplate::Enum(nb))
        | (TyTemplate::TypeAlias(na), TyTemplate::TypeAlias(nb)) => na.cmp(nb),
        (TyTemplate::EnumVariant(na, va), TyTemplate::EnumVariant(nb, vb)) => {
            na.cmp(nb).then_with(|| va.cmp(vb))
        }
        (
            TyTemplate::Function {
                params: pa,
                ret: ra,
                throws: ta,
            },
            TyTemplate::Function {
                params: pb,
                ret: rb,
                throws: tb,
            },
        ) => {
            for (x, y) in pa.iter().zip(pb.iter()) {
                let ord = x
                    .name
                    .cmp(&y.name)
                    .then_with(|| x.mode.cmp(&y.mode))
                    .then_with(|| cmp_template(&x.ty, &y.ty));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            pa.len()
                .cmp(&pb.len())
                .then_with(|| cmp_template(ra, rb))
                .then_with(|| cmp_template(ta, tb))
        }
        (TyTemplate::Future(va, ea), TyTemplate::Future(vb, eb)) => {
            cmp_template(va, vb).then_with(|| cmp_template(ea, eb))
        }
        (TyTemplate::TypeArgRef(ia), TyTemplate::TypeArgRef(ib)) => ia.cmp(ib),
        (
            TyTemplate::AssociatedTypeProjection {
                base: ba,
                interface: ia,
                member: ma,
            },
            TyTemplate::AssociatedTypeProjection {
                base: bb,
                interface: ib,
                member: mb,
            },
        ) => cmp_template(ba, bb)
            .then_with(|| cmp_template_interface(ia, ib))
            .then_with(|| ma.cmp(mb)),
        _ => Ordering::Equal,
    }
}

/// Deterministic structural total ordering over [`RuntimeInterfaceBound`] in
/// global `TypeDefId` space.
fn cmp_bound(a: &RuntimeInterfaceBound, b: &RuntimeInterfaceBound) -> Ordering {
    a.interface
        .cmp(&b.interface)
        .then_with(|| cmp_template_slice(&a.args, &b.args))
        .then_with(|| cmp_assoc_slice(&a.assoc, &b.assoc))
}

/// Recursively canonicalize a [`TyTemplate`] in global `TypeDefId` space:
/// sort union members with structural [`cmp_template`] and sort interface
/// associated-type bindings by `Name`.
fn canonicalize_template(tmpl: &mut TyTemplate) {
    match tmpl {
        TyTemplate::List(inner) => canonicalize_template(inner),
        TyTemplate::Map { key, value } => {
            canonicalize_template(key);
            canonicalize_template(value);
        }
        TyTemplate::Union(parts) => {
            for part in parts.iter_mut() {
                canonicalize_template(part);
            }
            parts.sort_by(cmp_template);
        }
        TyTemplate::Tuple(parts) | TyTemplate::Class(_, parts) => {
            for part in parts.iter_mut() {
                canonicalize_template(part);
            }
        }
        TyTemplate::Interface(_, args, assoc) => {
            for arg in args.iter_mut() {
                canonicalize_template(arg);
            }
            for (_, ty) in assoc.iter_mut() {
                canonicalize_template(ty);
            }
            assoc.sort_by(|(a, _), (b, _)| a.cmp(b));
        }
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => {
            for param in params.iter_mut() {
                canonicalize_template(&mut param.ty);
            }
            canonicalize_template(ret);
            canonicalize_template(throws);
        }
        TyTemplate::Future(val, err) => {
            canonicalize_template(val);
            canonicalize_template(err);
        }
        TyTemplate::AssociatedTypeProjection {
            base, interface, ..
        } => {
            canonicalize_template(base);
            for arg in &mut interface.generics {
                canonicalize_template(arg);
            }
            for (_, ty) in &mut interface.associated_types {
                canonicalize_template(ty);
            }
            interface
                .associated_types
                .sort_by(|(a, _), (b, _)| a.cmp(b));
        }
        TyTemplate::Int
        | TyTemplate::Bigint
        | TyTemplate::Float
        | TyTemplate::String
        | TyTemplate::Bool
        | TyTemplate::Null
        | TyTemplate::Uint8Array
        | TyTemplate::Literal(..)
        | TyTemplate::Enum(_)
        | TyTemplate::EnumVariant(..)
        | TyTemplate::Type
        | TyTemplate::Resource
        | TyTemplate::PromptAst
        | TyTemplate::TypeAlias(_)
        | TyTemplate::TypeArgRef(_)
        | TyTemplate::Unknown
        | TyTemplate::Never => {}
    }
}

fn canonicalize_bound(bound: &mut RuntimeInterfaceBound) {
    for arg in &mut bound.args {
        canonicalize_template(arg);
    }
    for (_, ty) in &mut bound.assoc {
        canonicalize_template(ty);
    }
    bound.assoc.sort_by(|(a, _), (b, _)| a.cmp(b));
}

/// Canonicalize an [`ImplKey`] into global `TypeDefId` space: recursively sort
/// `TyTemplate::Union` members, sort `bound.assoc` by `Name`, and sort each
/// generic parameter's bound conjunction using structural [`cmp_bound`].
fn canonicalize_impl_key(key: &ImplKey, type_map: &[TypeDefId]) -> ImplKey {
    let mut relocated = key.clone();
    TypeMap(type_map).visit_impl_key(&mut relocated);
    canonicalize_relocated_impl_key(&mut relocated);
    relocated
}

/// The canonicalization half of [`canonicalize_impl_key`], applied to a key
/// whose type ids are already in global space.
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
        bounds.sort_by(cmp_bound);
    }
}

/// Canonicalize a relocated [`ImplRule`]: the pattern and interface args
/// like [`canonicalize_impl_key`], plus `interface_assoc` sorted by name.
fn canonicalize_relocated_impl_rule(rule: &mut ImplRule) {
    canonicalize_template(&mut rule.for_ty_pattern);
    canonicalize_param_bounds(&mut rule.generic_param_bounds);
    for arg in &mut rule.interface_args {
        canonicalize_template(arg);
    }
    for (_, ty) in &mut rule.interface_assoc {
        canonicalize_template(ty);
    }
    rule.interface_assoc.sort_by(|(a, _), (b, _)| a.cmp(b));
}

fn canonicalize_func_key(
    key: &FuncKey,
    owner: PackageIdx,
    bound: &[PackageIdx],
    type_map: &[TypeDefId],
    global_map: &[GlobalId],
) -> CanonicalFuncKey {
    match key {
        FuncKey::Free(wire) => {
            let pkg = bound[wire.slot().0 as usize];
            CanonicalFuncKey::Free {
                pkg,
                namespace: wire.namespace().clone(),
                name: wire.name().clone(),
            }
        }
        FuncKey::Method { class, name } => CanonicalFuncKey::Method {
            class: type_map[class.as_usize()],
            name: name.clone(),
        },
        FuncKey::InterfaceDefault { interface, name } => CanonicalFuncKey::InterfaceDefault {
            interface: type_map[interface.as_usize()],
            name: name.clone(),
        },
        FuncKey::DefaultImplMethod { interface, name } => CanonicalFuncKey::DefaultImplMethod {
            interface: type_map[interface.as_usize()],
            name: name.clone(),
        },
        FuncKey::ImplMethod {
            slot,
            impl_key,
            name,
        } => {
            let pkg = bound[slot.0 as usize];
            CanonicalFuncKey::ImplMethod {
                pkg,
                impl_key: Box::new(canonicalize_impl_key(impl_key, type_map)),
                name: name.clone(),
            }
        }
        FuncKey::GlobalInit(global_id) => {
            CanonicalFuncKey::GlobalInit(global_map[global_id.as_usize()])
        }
        FuncKey::PackageInit => CanonicalFuncKey::PackageInit(owner),
        FuncKey::TestInit => CanonicalFuncKey::TestInit(owner),
        FuncKey::TagThunk {
            owner: type_owner,
            member,
            index,
        } => CanonicalFuncKey::TagThunk {
            owner: type_map[type_owner.as_usize()],
            member: *member,
            index: *index,
        },
        FuncKey::FunctionTagThunk { function, index } => CanonicalFuncKey::FunctionTagThunk {
            function: Box::new(canonicalize_func_key(
                function, owner, bound, type_map, global_map,
            )),
            index: *index,
        },
    }
}

fn build_func_exports(
    packages: &[ResolvedPackage<'_, '_>],
) -> Result<FxHashMap<CanonicalFuncKey, FuncId>, MirLinkError> {
    let mut func_exports = FxHashMap::default();

    for package in packages {
        let pkg = package.pkg;
        // Local functions always carry `DepSlot::SELF` in `Free`/`ImplMethod`.
        let self_bound = [pkg];

        for (local_id, local_func) in package.input.module.funcs.iter_locals() {
            let global_id = FuncId::new(package.layout.funcs.start + local_id.raw());
            let canonical = canonicalize_func_key(
                &local_func.key,
                pkg,
                &self_bound,
                &package.type_map,
                &package.global_map,
            );
            if func_exports.insert(canonical.clone(), global_id).is_some() {
                return Err(MirLinkError::DuplicateExport {
                    package: package.input.display_name.clone(),
                    kind: "func",
                    detail: format!("{canonical:?}"),
                });
            }
        }
    }

    Ok(func_exports)
}

fn relocate_package(
    package: &ResolvedPackage<'_, '_>,
    func_exports: &FxHashMap<CanonicalFuncKey, FuncId>,
) -> Result<RelocatedPackage, MirLinkError> {
    let ResolvedPackage {
        pkg,
        input,
        meta_digest,
        bound,
        ref layout,
        ref type_map,
        ref global_map,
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
        let canonical = canonicalize_func_key(import_key, pkg, bound, type_map, global_map);
        let global_id = func_exports.get(&canonical).copied().ok_or_else(|| {
            MirLinkError::UnresolvedFuncImport {
                package: input.display_name.clone(),
                detail: format!("{canonical:?}"),
            }
        })?;
        func_map.push(global_id);
    }

    let ctx = Relocator {
        bound,
        files: &file_map,
        types: type_map,
        globals: global_map,
        funcs: &func_map,
    };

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

/// Maps package-local type ids to global ids; the only ids an [`ImplKey`]
/// carries.
struct TypeMap<'a>(&'a [TypeDefId]);

impl MirVisitorMut for TypeMap<'_> {
    fn visit_type_def(&mut self, id: &mut TypeDefId) {
        *id = self.0[id.as_usize()];
    }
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
            let target_pkg = self.bound[slot.0 as usize];
            *slot = baml_type::wire::DepSlot(target_pkg.raw());
        }
        self.super_rvalue(rvalue);
    }
}
