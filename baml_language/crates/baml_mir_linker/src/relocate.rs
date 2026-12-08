//! Phase 1 prefix sums + canonical export maps, and Phase 2 parallel relocation
//! into a global-ID-addressed [`LinkedMirProgram`].

use std::{cmp::Ordering, ops::Range};

use baml_base::Name;
use baml_bcu::{
    BcuFileId, BcuSpan, FuncId, FuncKey, GlobalId, LocalClassDecl, LocalClassField, LocalFunc,
    LocalGlobal, LocalInterfaceDecl, LocalInterfaceField, LocalInterfaceMethod, LocalTypeDecl,
    LocalTypeDef, TypeDefId, WellKnownType,
    mir::{
        AggregateKind, BasicBlock, BoundFrame, Constant, ImplKey, ImplRule, InlineCallee,
        InlineScope, LocalDecl, MirFunction, MirFunctionBody, MirFunctionKind, Operand, RealizedTy,
        RuntimeInterface, RuntimeInterfaceBound, RuntimeSignature, RuntimeTy, Rvalue, Statement,
        StatementKind, SwitchKey, Terminator, TyTemplate, TyTemplateInterface, TypeTest,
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
    ImplMethod {
        pkg: PackageIdx,
        impl_key: Box<ImplKey>,
        name: Name,
    },
    GlobalInit(GlobalId),
    PackageInit(PackageIdx),
    TestInit(PackageIdx),
}

/// Prefix-sum global ID ranges for one package.
#[derive(Clone, Debug)]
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

type PackageSymbolMaps = (Vec<TypeDefId>, Vec<GlobalId>);

/// Run Phase 1 prefix sums + export resolution and Phase 2 parallel relocation.
pub(crate) fn link_and_relocate(
    inputs: &[MirPackageInput<'_>],
    root_package: PackageIdx,
    meta_digests: &[Digest],
    bound_deps: &[Vec<PackageIdx>],
    init_order: Vec<PackageIdx>,
) -> Result<LinkedMirProgram, MirLinkError> {
    // 1. Prefix sums over files, local type_defs, local globals, local funcs.
    let (layouts, total_files, total_types, total_globals, total_funcs) =
        compute_prefix_sums(inputs)?;

    // 2. Build read-only type & global canonical export maps.
    let (type_exports, global_exports) = build_type_and_global_exports(inputs, &layouts)?;

    // 3. Resolve every package's `type_map` and `global_map` (trivially parallel),
    //    checking results in `PackageIdx` order for deterministic error reporting.
    let type_and_global_results: Vec<Result<PackageSymbolMaps, MirLinkError>> = inputs
        .par_iter()
        .enumerate()
        .map(|(pkg_idx, input)| {
            let pkg = PackageIdx::of(pkg_idx);
            let type_map = resolve_type_map(
                inputs,
                pkg,
                input,
                &bound_deps[pkg_idx],
                &layouts[pkg_idx],
                &type_exports,
            )?;
            let global_map = resolve_global_map(
                inputs,
                pkg,
                input,
                &bound_deps[pkg_idx],
                &layouts[pkg_idx],
                &global_exports,
            )?;
            Ok((type_map, global_map))
        })
        .collect();
    let type_and_global_maps: Vec<PackageSymbolMaps> = type_and_global_results
        .into_iter()
        .collect::<Result<Vec<_>, MirLinkError>>()?;

    // 4. Populate `func_exports` using global `TypeDefId`s / `GlobalId`s.
    let func_exports = build_func_exports(inputs, &layouts, &type_and_global_maps)?;

    // 5. Phase 2: 100% parallel per-package function import resolution & MIR relocation,
    //    checking results in `PackageIdx` order for deterministic error reporting.
    let relocated_results: Vec<Result<RelocatedPackage, MirLinkError>> = inputs
        .par_iter()
        .enumerate()
        .map(|(pkg_idx, input)| {
            let pkg = PackageIdx::of(pkg_idx);
            let (type_map, global_map) = &type_and_global_maps[pkg_idx];
            relocate_package(
                pkg,
                input,
                meta_digests[pkg_idx],
                &bound_deps[pkg_idx],
                &layouts[pkg_idx],
                type_map,
                global_map,
                &func_exports,
            )
        })
        .collect();
    let relocated: Vec<RelocatedPackage> = relocated_results
        .into_iter()
        .collect::<Result<Vec<_>, MirLinkError>>()?;

    // 6. Concatenate per-package vectors in deterministic `PackageIdx(0..N)` order.
    let mut packages = Vec::with_capacity(inputs.len());
    let mut files = Vec::with_capacity(total_files);
    let mut type_defs = Vec::with_capacity(total_types);
    let mut globals = Vec::with_capacity(total_globals);
    let mut funcs = Vec::with_capacity(total_funcs);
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

fn compute_prefix_sums(
    inputs: &[MirPackageInput<'_>],
) -> Result<(Vec<PackageLayout>, usize, usize, usize, usize), MirLinkError> {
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

    Ok((
        layouts,
        file_cursor as usize,
        type_cursor as usize,
        global_cursor as usize,
        func_cursor as usize,
    ))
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

#[allow(clippy::type_complexity)]
fn build_type_and_global_exports(
    inputs: &[MirPackageInput<'_>],
    layouts: &[PackageLayout],
) -> Result<
    (
        FxHashMap<(PackageIdx, Vec<Name>, Name), TypeDefId>,
        FxHashMap<(PackageIdx, Vec<Name>, Name), GlobalId>,
    ),
    MirLinkError,
> {
    let mut type_exports = FxHashMap::default();
    let mut global_exports = FxHashMap::default();

    for (pkg_idx, input) in inputs.iter().enumerate() {
        let pkg = PackageIdx::of(pkg_idx);
        let layout = &layouts[pkg_idx];

        for (local_id, local_ty) in input.module.type_defs.iter_locals() {
            let global_id = TypeDefId::new(layout.type_defs.start + local_id.raw());
            let key = (pkg, local_ty.namespace.clone(), local_ty.name.clone());
            if type_exports.insert(key, global_id).is_some() {
                return Err(MirLinkError::DuplicateExport {
                    package: input.display_name.clone(),
                    kind: "type",
                    detail: format_path(&local_ty.namespace, &local_ty.name),
                });
            }
        }

        for (local_id, local_global) in input.module.globals.iter_locals() {
            let global_id = GlobalId::new(layout.globals.start + local_id.raw());
            let key = (
                pkg,
                local_global.namespace.clone(),
                local_global.name.clone(),
            );
            if global_exports.insert(key, global_id).is_some() {
                return Err(MirLinkError::DuplicateExport {
                    package: input.display_name.clone(),
                    kind: "global",
                    detail: format_path(&local_global.namespace, &local_global.name),
                });
            }
        }
    }

    Ok((type_exports, global_exports))
}

fn resolve_type_map(
    inputs: &[MirPackageInput<'_>],
    _pkg: PackageIdx,
    input: &MirPackageInput<'_>,
    bound: &[PackageIdx],
    layout: &PackageLayout,
    type_exports: &FxHashMap<(PackageIdx, Vec<Name>, Name), TypeDefId>,
) -> Result<Vec<TypeDefId>, MirLinkError> {
    let table = &input.module.type_defs;
    let mut map = Vec::with_capacity(table.len());

    for idx in 0..table.local_len() {
        let local_u32 = u32::try_from(idx).expect("local_len fits u32");
        map.push(TypeDefId::new(layout.type_defs.start + local_u32));
    }

    for import in table.imports() {
        let wire = import.wire_name();
        let target_pkg = bound[wire.slot().0 as usize];
        let lookup = (target_pkg, wire.namespace().clone(), wire.name().clone());
        let global_id = type_exports.get(&lookup).copied().ok_or_else(|| {
            MirLinkError::UnresolvedTypeImport {
                package: input.display_name.clone(),
                target_pkg: inputs[target_pkg.as_usize()].display_name.clone(),
                path: format_path(wire.namespace(), wire.name()),
            }
        })?;
        map.push(global_id);
    }

    Ok(map)
}

fn resolve_global_map(
    inputs: &[MirPackageInput<'_>],
    _pkg: PackageIdx,
    input: &MirPackageInput<'_>,
    bound: &[PackageIdx],
    layout: &PackageLayout,
    global_exports: &FxHashMap<(PackageIdx, Vec<Name>, Name), GlobalId>,
) -> Result<Vec<GlobalId>, MirLinkError> {
    let table = &input.module.globals;
    let mut map = Vec::with_capacity(table.len());

    for idx in 0..table.local_len() {
        let local_u32 = u32::try_from(idx).expect("local_len fits u32");
        map.push(GlobalId::new(layout.globals.start + local_u32));
    }

    for import in table.imports() {
        let wire = import.wire_name();
        let target_pkg = bound[wire.slot().0 as usize];
        let lookup = (target_pkg, wire.namespace().clone(), wire.name().clone());
        let global_id = global_exports.get(&lookup).copied().ok_or_else(|| {
            MirLinkError::UnresolvedGlobalImport {
                package: input.display_name.clone(),
                target_pkg: inputs[target_pkg.as_usize()].display_name.clone(),
                path: format_path(wire.namespace(), wire.name()),
            }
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
    let mut relocated = relocate_impl_key(key, type_map);
    canonicalize_template(&mut relocated.for_ty_pattern);
    for arg in &mut relocated.interface_args {
        canonicalize_template(arg);
    }
    for bounds in &mut relocated.generic_param_bounds {
        for bound in bounds.iter_mut() {
            canonicalize_bound(bound);
        }
        bounds.sort_by(cmp_bound);
    }
    relocated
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
    }
}

fn build_func_exports(
    inputs: &[MirPackageInput<'_>],
    layouts: &[PackageLayout],
    type_and_global_maps: &[(Vec<TypeDefId>, Vec<GlobalId>)],
) -> Result<FxHashMap<CanonicalFuncKey, FuncId>, MirLinkError> {
    let mut func_exports = FxHashMap::default();

    for (pkg_idx, input) in inputs.iter().enumerate() {
        let pkg = PackageIdx::of(pkg_idx);
        let layout = &layouts[pkg_idx];
        let (type_map, global_map) = &type_and_global_maps[pkg_idx];
        // Local functions always carry `DepSlot::SELF` in `Free`/`ImplMethod`.
        let self_bound = [pkg];

        for (local_id, local_func) in input.module.funcs.iter_locals() {
            let global_id = FuncId::new(layout.funcs.start + local_id.raw());
            let canonical =
                canonicalize_func_key(&local_func.key, pkg, &self_bound, type_map, global_map);
            if func_exports.insert(canonical.clone(), global_id).is_some() {
                return Err(MirLinkError::DuplicateExport {
                    package: input.display_name.clone(),
                    kind: "func",
                    detail: format!("{canonical:?}"),
                });
            }
        }
    }

    Ok(func_exports)
}

#[allow(clippy::too_many_arguments)]
fn relocate_package(
    pkg: PackageIdx,
    input: &MirPackageInput<'_>,
    meta_digest: Digest,
    bound: &[PackageIdx],
    layout: &PackageLayout,
    type_map: &[TypeDefId],
    global_map: &[GlobalId],
    func_exports: &FxHashMap<CanonicalFuncKey, FuncId>,
) -> Result<RelocatedPackage, MirLinkError> {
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
        .map(|td| (pkg, ctx.relocate_local_type_def(td)))
        .collect();
    let globals = m
        .globals
        .locals()
        .iter()
        .map(|g| (pkg, ctx.relocate_local_global(g)))
        .collect();
    let funcs = m
        .funcs
        .locals()
        .iter()
        .map(|f| (pkg, ctx.relocate_local_func(f)))
        .collect();
    let impl_rules = m
        .impl_rules
        .iter()
        .map(|r| (pkg, ctx.relocate_impl_rule(r)))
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

fn relocate_template_with(ty: &TyTemplate, type_map: &[TypeDefId]) -> TyTemplate {
    ty.map_heads(&mut |id: &TypeDefId| type_map[id.as_usize()])
}

fn relocate_bound_with(
    bound: &RuntimeInterfaceBound,
    type_map: &[TypeDefId],
) -> RuntimeInterfaceBound {
    RuntimeInterfaceBound {
        interface: type_map[bound.interface.as_usize()],
        args: bound
            .args
            .iter()
            .map(|t| relocate_template_with(t, type_map))
            .collect(),
        assoc: bound
            .assoc
            .iter()
            .map(|(n, t)| (n.clone(), relocate_template_with(t, type_map)))
            .collect(),
    }
}

fn relocate_impl_key(key: &ImplKey, type_map: &[TypeDefId]) -> ImplKey {
    ImplKey {
        interface: type_map[key.interface.as_usize()],
        for_ty_pattern: relocate_template_with(&key.for_ty_pattern, type_map),
        interface_args: key
            .interface_args
            .iter()
            .map(|t| relocate_template_with(t, type_map))
            .collect(),
        generic_param_bounds: key
            .generic_param_bounds
            .iter()
            .map(|bs| {
                bs.iter()
                    .map(|b| relocate_bound_with(b, type_map))
                    .collect()
            })
            .collect(),
    }
}

struct Relocator<'a> {
    files: &'a [BcuFileId],
    types: &'a [TypeDefId],
    globals: &'a [GlobalId],
    funcs: &'a [FuncId],
}

impl Relocator<'_> {
    fn file(&self, id: BcuFileId) -> BcuFileId {
        self.files[id.as_usize()]
    }

    fn type_def(&self, id: TypeDefId) -> TypeDefId {
        self.types[id.as_usize()]
    }

    fn global(&self, id: GlobalId) -> GlobalId {
        self.globals[id.as_usize()]
    }

    fn func(&self, id: FuncId) -> FuncId {
        self.funcs[id.as_usize()]
    }

    fn opt_span(&self, span: Option<BcuSpan>) -> Option<BcuSpan> {
        span.map(|s| BcuSpan::new(self.file(s.file), s.start, s.end))
    }

    fn runtime_ty(&self, ty: &RuntimeTy) -> RuntimeTy {
        ty.map_heads(&mut |id: &TypeDefId| self.type_def(*id))
    }

    fn realized_ty(&self, ty: &RealizedTy) -> RealizedTy {
        ty.map_heads(&mut |id: &TypeDefId| self.type_def(*id))
    }

    fn template(&self, ty: &TyTemplate) -> TyTemplate {
        relocate_template_with(ty, self.types)
    }

    fn runtime_interface(&self, iface: &RuntimeInterface) -> RuntimeInterface {
        iface.map_heads(&mut |id: &TypeDefId| self.type_def(*id))
    }

    fn template_interface(&self, iface: &TyTemplateInterface) -> TyTemplateInterface {
        iface.map_heads(&mut |id: &TypeDefId| self.type_def(*id))
    }

    fn bound(&self, bound: &RuntimeInterfaceBound) -> RuntimeInterfaceBound {
        relocate_bound_with(bound, self.types)
    }

    fn relocate_local_type_def(&self, td: &LocalTypeDef) -> LocalTypeDef {
        let decl = match &td.decl {
            LocalTypeDecl::Class(c) => LocalTypeDecl::Class(LocalClassDecl {
                fields: c
                    .fields
                    .iter()
                    .map(|f| LocalClassField {
                        name: f.name.clone(),
                        ty: self.runtime_ty(&f.ty),
                        template: self.template(&f.template),
                        description: f.description.clone(),
                        alias: f.alias.clone(),
                        docstring: f.docstring.clone(),
                        skip: f.skip,
                        stream_done: f.stream_done,
                        must_exist: f.must_exist,
                        json_rename: f.json_rename.clone(),
                        json_flatten: f.json_flatten,
                        json_fallback: f.json_fallback,
                        json_omit_null: f.json_omit_null,
                        redact: f.redact,
                    })
                    .collect(),
                description: c.description.clone(),
                alias: c.alias.clone(),
                docstring: c.docstring.clone(),
                stream_done: c.stream_done,
                redact: c.redact,
                is_panic: c.is_panic,
                declared_crossing: c.declared_crossing,
                media: c.media,
                rust_type__vm_only: c.rust_type__vm_only,
                rust: c.rust.clone(),
                generic_param_count: c.generic_param_count,
                methods: c
                    .methods
                    .iter()
                    .map(|(n, f)| (n.clone(), self.func(*f)))
                    .collect(),
                cleanup: c.cleanup.map(|f| self.func(f)),
                json_omit_nulls: c.json_omit_nulls,
            }),
            LocalTypeDecl::Enum(e) => LocalTypeDecl::Enum(e.clone()),
            LocalTypeDecl::Interface(i) => LocalTypeDecl::Interface(LocalInterfaceDecl {
                args: i
                    .args
                    .iter()
                    .map(|(n, bs)| {
                        (
                            n.clone(),
                            bs.iter().map(|b| self.runtime_interface(b)).collect(),
                        )
                    })
                    .collect(),
                in_class_only: i.in_class_only,
                requires: i
                    .requires
                    .iter()
                    .map(|r| self.runtime_interface(r))
                    .collect(),
                assoc: i
                    .assoc
                    .iter()
                    .map(|(n, r)| (n.clone(), r.as_ref().map(|r| self.runtime_interface(r))))
                    .collect(),
                fields: i
                    .fields
                    .iter()
                    .map(|f| LocalInterfaceField {
                        name: f.name.clone(),
                        ty: self.runtime_ty(&f.ty),
                        docstring: f.docstring.clone(),
                    })
                    .collect(),
                methods: i
                    .methods
                    .iter()
                    .map(|m| LocalInterfaceMethod {
                        name: m.name.clone(),
                        args: m.args.iter().map(|a| self.runtime_ty(a)).collect(),
                        kwargs: m
                            .kwargs
                            .iter()
                            .map(|(n, t)| (n.clone(), self.runtime_ty(t)))
                            .collect(),
                        returns: self.runtime_ty(&m.returns),
                        errors: self.runtime_ty(&m.errors),
                        default: m.default.map(|f| self.func(f)),
                    })
                    .collect(),
                structural_default: i.structural_default.as_ref().map(|(s, methods)| {
                    (
                        *s,
                        methods
                            .iter()
                            .map(|(m, f)| (m.clone(), self.func(*f)))
                            .collect(),
                    )
                }),
            }),
            LocalTypeDecl::RecursiveTypeAlias { definition } => LocalTypeDecl::RecursiveTypeAlias {
                definition: self.realized_ty(definition),
            },
        };
        LocalTypeDef {
            namespace: td.namespace.clone(),
            name: td.name.clone(),
            decl,
        }
    }

    fn relocate_local_global(&self, g: &LocalGlobal) -> LocalGlobal {
        LocalGlobal {
            namespace: g.namespace.clone(),
            name: g.name.clone(),
            ty: self.runtime_ty(&g.ty),
            span: self.opt_span(g.span),
        }
    }

    fn relocate_local_func(&self, lf: &LocalFunc) -> LocalFunc {
        let key = match &lf.key {
            FuncKey::Free(w) => FuncKey::Free(w.clone()),
            FuncKey::Method { class, name } => FuncKey::Method {
                class: self.type_def(*class),
                name: name.clone(),
            },
            FuncKey::InterfaceDefault { interface, name } => FuncKey::InterfaceDefault {
                interface: self.type_def(*interface),
                name: name.clone(),
            },
            FuncKey::ImplMethod {
                slot,
                impl_key,
                name,
            } => FuncKey::ImplMethod {
                slot: *slot,
                impl_key: Box::new(canonicalize_impl_key(impl_key, self.types)),
                name: name.clone(),
            },
            FuncKey::GlobalInit(g) => FuncKey::GlobalInit(self.global(*g)),
            FuncKey::PackageInit => FuncKey::PackageInit,
            FuncKey::TestInit => FuncKey::TestInit,
        };
        LocalFunc {
            key,
            file: lf.file.map(|f| self.file(f)),
            body: self.relocate_mir_function(&lf.body),
        }
    }

    fn relocate_impl_rule(&self, rule: &ImplRule) -> ImplRule {
        let mut for_ty_pattern = self.template(&rule.for_ty_pattern);
        canonicalize_template(&mut for_ty_pattern);
        let generic_param_bounds = rule
            .generic_param_bounds
            .iter()
            .map(|bs| {
                let mut bounds: Vec<RuntimeInterfaceBound> = bs
                    .iter()
                    .map(|b| {
                        let mut relocated = self.bound(b);
                        canonicalize_bound(&mut relocated);
                        relocated
                    })
                    .collect();
                bounds.sort_by(cmp_bound);
                bounds
            })
            .collect();
        let interface_args = rule
            .interface_args
            .iter()
            .map(|t| {
                let mut relocated = self.template(t);
                canonicalize_template(&mut relocated);
                relocated
            })
            .collect();
        let mut interface_assoc: Vec<(Name, TyTemplate)> = rule
            .interface_assoc
            .iter()
            .map(|(n, t)| {
                let mut relocated = self.template(t);
                canonicalize_template(&mut relocated);
                (n.clone(), relocated)
            })
            .collect();
        interface_assoc.sort_by(|(a, _), (b, _)| a.cmp(b));
        ImplRule {
            interface: self.type_def(rule.interface),
            for_ty_pattern,
            generic_param_bounds,
            interface_args,
            interface_assoc,
            generic_arity: rule.generic_arity,
            methods: rule
                .methods
                .iter()
                .map(|(n, f)| (n.clone(), self.func(*f)))
                .collect(),
            field_links: rule.field_links.clone(),
        }
    }

    fn relocate_mir_function(&self, func: &MirFunction) -> MirFunction {
        let kind = match &func.kind {
            MirFunctionKind::Bytecode(body) => {
                MirFunctionKind::Bytecode(self.relocate_mir_body(body))
            }
            MirFunctionKind::Builtin {
                kind,
                native_key__vm_only: native_key,
                rust,
            } => MirFunctionKind::Builtin {
                kind: *kind,
                native_key__vm_only: native_key.clone(),
                rust: rust.clone(),
            },
        };
        MirFunction {
            arity: func.arity,
            span: self.opt_span(func.span),
            kind,
            lambdas: func
                .lambdas
                .iter()
                .map(|l| self.relocate_mir_function(l))
                .collect(),
            synthetic: func.synthetic,
            layout: func.layout.clone(),
            signature: func
                .signature
                .as_ref()
                .map(|sig| self.relocate_signature(sig)),
            origin: func.origin,
            body_meta: func.body_meta,
            trace_passthrough: func.trace_passthrough,
            has_trace_hook: func.has_trace_hook,
            inline_scopes: func
                .inline_scopes
                .iter()
                .map(|s| self.relocate_inline_scope(s))
                .collect(),
        }
    }

    fn relocate_signature(&self, sig: &RuntimeSignature) -> RuntimeSignature {
        RuntimeSignature {
            param_names: sig.param_names.clone(),
            param_types: sig.param_types.iter().map(|t| self.template(t)).collect(),
            param_has_default: sig.param_has_default.clone(),
            return_type: self.template(&sig.return_type),
            throws_type: self.template(&sig.throws_type),
            docstring: sig.docstring.clone(),
            display_type_params: sig.display_type_params.clone(),
            type_param_names: sig.type_param_names.clone(),
            generic_param_bounds: sig
                .generic_param_bounds
                .iter()
                .map(|bs| bs.iter().map(|b| self.bound(b)).collect())
                .collect(),
            display_param_types: sig.display_param_types.clone(),
            display_return_type: sig.display_return_type.clone(),
            param_defaults: sig.param_defaults.clone(),
        }
    }

    fn relocate_inline_scope(&self, scope: &InlineScope) -> InlineScope {
        InlineScope {
            callee: self.relocate_inline_callee(&scope.callee),
            call_span: self.opt_span(scope.call_span),
            parent: scope.parent,
        }
    }

    fn relocate_inline_callee(&self, callee: &InlineCallee) -> InlineCallee {
        match callee {
            InlineCallee::Func(id) => InlineCallee::Func(self.func(*id)),
            InlineCallee::Synthetic {
                parent,
                kind,
                ordinal,
            } => InlineCallee::Synthetic {
                parent: Box::new(self.relocate_inline_callee(parent)),
                kind: *kind,
                ordinal: *ordinal,
            },
        }
    }

    fn relocate_mir_body(&self, body: &MirFunctionBody) -> MirFunctionBody {
        MirFunctionBody {
            blocks: body.blocks.iter().map(|b| self.relocate_block(b)).collect(),
            entry: body.entry,
            locals: body
                .locals
                .iter()
                .map(|l| LocalDecl {
                    name: l.name.clone(),
                    ty: self.runtime_ty(&l.ty),
                    span: self.opt_span(l.span),
                    scope_span: self.opt_span(l.scope_span),
                    is_captured: l.is_captured,
                    maybe_omitted: l.maybe_omitted,
                    checked_unknown: l.checked_unknown,
                })
                .collect(),
            captures: body
                .captures
                .iter()
                .map(|c| c.as_ref().map(|ty| self.runtime_ty(ty)))
                .collect(),
        }
    }

    fn relocate_block(&self, block: &BasicBlock) -> BasicBlock {
        BasicBlock {
            id: block.id,
            statements: block
                .statements
                .iter()
                .map(|s| Statement {
                    kind: self.relocate_statement_kind(&s.kind),
                    span: self.opt_span(s.span),
                })
                .collect(),
            terminator: block
                .terminator
                .as_ref()
                .map(|t| self.relocate_terminator(t)),
            span: self.opt_span(block.span),
            terminator_span: self.opt_span(block.terminator_span),
            unwind: block.unwind,
            handling: block.handling,
            landing: block.landing,
            shielded: block.shielded,
            inline: block.inline,
        }
    }

    fn relocate_statement_kind(&self, kind: &StatementKind) -> StatementKind {
        match kind {
            StatementKind::Assign { destination, value } => StatementKind::Assign {
                destination: destination.clone(),
                value: self.relocate_rvalue(value),
            },
            StatementKind::Drop(place) => StatementKind::Drop(place.clone()),
            StatementKind::FreshCell { local, carry_value } => StatementKind::FreshCell {
                local: *local,
                carry_value: *carry_value,
            },
            StatementKind::Intrinsic { op, args } => StatementKind::Intrinsic {
                op: *op,
                args: args.iter().map(|a| self.relocate_operand(a)).collect(),
            },
            StatementKind::VirtualFieldStore {
                iface,
                receiver,
                field_index,
                field,
                value,
            } => StatementKind::VirtualFieldStore {
                iface: self.template_interface(iface),
                receiver: self.relocate_operand(receiver),
                field_index: *field_index,
                field: field.clone(),
                value: self.relocate_operand(value),
            },
            StatementKind::StoreGlobal { global, value } => StatementKind::StoreGlobal {
                global: self.global(*global),
                value: self.relocate_operand(value),
            },
            StatementKind::Nop => StatementKind::Nop,
        }
    }

    fn relocate_terminator(&self, term: &Terminator) -> Terminator {
        match term {
            Terminator::Goto { target } => Terminator::Goto { target: *target },
            Terminator::Branch {
                condition,
                then_block,
                else_block,
            } => Terminator::Branch {
                condition: self.relocate_operand(condition),
                then_block: *then_block,
                else_block: *else_block,
            },
            Terminator::NarrowBind {
                source,
                test,
                destination,
                then_block,
                else_block,
            } => Terminator::NarrowBind {
                source: self.relocate_operand(source),
                test: self.relocate_type_test(test),
                destination: *destination,
                then_block: *then_block,
                else_block: *else_block,
            },
            Terminator::Switch {
                discriminant,
                arms,
                otherwise,
                exhaustive,
                arm_names,
            } => Terminator::Switch {
                discriminant: self.relocate_operand(discriminant),
                arms: arms
                    .iter()
                    .map(|&(k, target)| (self.relocate_switch_key(k), target))
                    .collect(),
                otherwise: *otherwise,
                exhaustive: *exhaustive,
                arm_names: arm_names
                    .iter()
                    .map(|(k, name)| (self.relocate_switch_key(*k), name.clone()))
                    .collect(),
            },
            Terminator::Return => Terminator::Return,
            Terminator::Call {
                has_trace,
                callee,
                args,
                ntypeargs,
                destination,
                target,
                unwind,
            } => Terminator::Call {
                has_trace: *has_trace,
                callee: self.relocate_operand(callee),
                args: args.iter().map(|a| self.relocate_operand(a)).collect(),
                ntypeargs: *ntypeargs,
                destination: destination.clone(),
                target: *target,
                unwind: *unwind,
            },
            Terminator::CallValue {
                has_trace,
                layout,
                callee,
                args,
                destination,
                target,
                unwind,
            } => Terminator::CallValue {
                has_trace: *has_trace,
                layout: layout.clone(),
                callee: self.relocate_operand(callee),
                args: args.iter().map(|a| self.relocate_operand(a)).collect(),
                destination: destination.clone(),
                target: *target,
                unwind: *unwind,
            },
            Terminator::VirtualCall {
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
            } => Terminator::VirtualCall {
                has_trace: *has_trace,
                layout: layout.clone(),
                iface: self.template_interface(iface),
                method: method.clone(),
                args: args.iter().map(|a| self.relocate_operand(a)).collect(),
                ntypeargs: *ntypeargs,
                self_arg: *self_arg,
                destination: destination.clone(),
                target: *target,
                unwind: *unwind,
            },
            Terminator::Unreachable => Terminator::Unreachable,
            Terminator::Spawn {
                plan,
                future,
                resume,
            } => Terminator::Spawn {
                plan: self.relocate_operand(plan),
                future: future.clone(),
                resume: *resume,
            },
            Terminator::Await {
                future,
                destination,
                target,
                unwind,
            } => Terminator::Await {
                future: future.clone(),
                destination: destination.clone(),
                target: *target,
                unwind: *unwind,
            },
            Terminator::HeapCall {
                op,
                type_args,
                args,
                destination,
                target,
                unwind,
            } => Terminator::HeapCall {
                op: *op,
                type_args: type_args.iter().map(|a| self.relocate_operand(a)).collect(),
                args: args.iter().map(|a| self.relocate_operand(a)).collect(),
                destination: destination.clone(),
                target: *target,
                unwind: *unwind,
            },
            Terminator::Throw { value } => Terminator::Throw {
                value: self.relocate_operand(value),
            },
            Terminator::Rethrow { value, context } => Terminator::Rethrow {
                value: self.relocate_operand(value),
                context: self.relocate_operand(context),
            },
        }
    }

    fn relocate_switch_key(&self, key: SwitchKey) -> SwitchKey {
        match key {
            SwitchKey::Int(v) => SwitchKey::Int(v),
            SwitchKey::Class(id) => SwitchKey::Class(self.type_def(id)),
        }
    }

    fn relocate_type_test(&self, test: &TypeTest) -> TypeTest {
        match test {
            TypeTest::Class { class, args } => TypeTest::Class {
                class: self.type_def(*class),
                args: args.iter().map(|t| self.template(t)).collect(),
            },
            TypeTest::Enum(id) => TypeTest::Enum(self.type_def(*id)),
            TypeTest::Template(t) => TypeTest::Template(self.template(t)),
        }
    }

    fn relocate_rvalue(&self, rvalue: &Rvalue) -> Rvalue {
        match rvalue {
            Rvalue::TraceHookSettings { with_settings } => Rvalue::TraceHookSettings {
                with_settings: *with_settings,
            },
            Rvalue::Use(op) => Rvalue::Use(self.relocate_operand(op)),
            Rvalue::Narrow(op) => Rvalue::Narrow(self.relocate_operand(op)),
            Rvalue::Widen(op) => Rvalue::Widen(self.relocate_operand(op)),
            Rvalue::IsOmitted(p) => Rvalue::IsOmitted(p.clone()),
            Rvalue::Take(p) => Rvalue::Take(p.clone()),
            Rvalue::BinaryOp {
                op,
                kind,
                left,
                right,
            } => Rvalue::BinaryOp {
                op: *op,
                kind: *kind,
                left: self.relocate_operand(left),
                right: self.relocate_operand(right),
            },
            Rvalue::UnaryOp { op, operand } => Rvalue::UnaryOp {
                op: *op,
                operand: self.relocate_operand(operand),
            },
            Rvalue::Convert { from, to, operand } => Rvalue::Convert {
                from: *from,
                to: *to,
                operand: self.relocate_operand(operand),
            },
            Rvalue::ConcatStrings(parts) => {
                Rvalue::ConcatStrings(parts.iter().map(|p| self.relocate_operand(p)).collect())
            }
            Rvalue::Heap { op, args } => Rvalue::Heap {
                op: *op,
                args: args.iter().map(|a| self.relocate_operand(a)).collect(),
            },
            Rvalue::Array(elem_ty, elems) => Rvalue::Array(
                self.template(elem_ty),
                elems.iter().map(|e| self.relocate_operand(e)).collect(),
            ),
            Rvalue::Uint8Array(bytes) => Rvalue::Uint8Array(bytes.clone()),
            Rvalue::Map(key_ty, val_ty, entries) => Rvalue::Map(
                self.template(key_ty),
                self.template(val_ty),
                entries
                    .iter()
                    .map(|(k, v)| (self.relocate_operand(k), self.relocate_operand(v)))
                    .collect(),
            ),
            Rvalue::Aggregate { kind, fields } => {
                let kind = match kind {
                    AggregateKind::Array => AggregateKind::Array,
                    AggregateKind::Class {
                        class,
                        type_arg_templates,
                        finalizable,
                    } => AggregateKind::Class {
                        class: self.type_def(*class),
                        type_arg_templates: type_arg_templates
                            .iter()
                            .map(|t| self.template(t))
                            .collect(),
                        finalizable: *finalizable,
                    },
                    AggregateKind::Tuple { element_templates } => AggregateKind::Tuple {
                        element_templates: element_templates
                            .iter()
                            .map(|t| self.template(t))
                            .collect(),
                    },
                };
                Rvalue::Aggregate {
                    kind,
                    fields: fields.iter().map(|f| self.relocate_operand(f)).collect(),
                }
            }
            Rvalue::Discriminant(p) => Rvalue::Discriminant(p.clone()),
            Rvalue::TypeTag(p) => Rvalue::TypeTag(p.clone()),
            Rvalue::Len(p) => Rvalue::Len(p.clone()),
            Rvalue::IsType { operand, test } => Rvalue::IsType {
                operand: self.relocate_operand(operand),
                test: self.relocate_type_test(test),
            },
            Rvalue::IsTypeTag { operand, tag } => Rvalue::IsTypeTag {
                operand: self.relocate_operand(operand),
                tag: *tag,
            },
            Rvalue::SatisfiesBound { ty, bound } => Rvalue::SatisfiesBound {
                ty: self.relocate_operand(ty),
                bound: self.template_interface(bound),
            },
            Rvalue::MakeClosure {
                lambda_idx,
                captures,
                type_arg_templates,
            } => Rvalue::MakeClosure {
                lambda_idx: *lambda_idx,
                captures: captures.iter().map(|c| self.relocate_operand(c)).collect(),
                type_arg_templates: type_arg_templates
                    .iter()
                    .map(|t| self.template(t))
                    .collect(),
            },
            Rvalue::MakeBoundMethod {
                func,
                receiver,
                frame,
            } => Rvalue::MakeBoundMethod {
                func: self.func(*func),
                receiver: self.relocate_operand(receiver),
                frame: match frame {
                    BoundFrame::Receiver => BoundFrame::Receiver,
                    BoundFrame::Explicit(templates) => {
                        BoundFrame::Explicit(templates.iter().map(|t| self.template(t)).collect())
                    }
                },
            },
            Rvalue::MakeVirtualBoundMethod {
                iface,
                method,
                receiver,
                type_args,
            } => Rvalue::MakeVirtualBoundMethod {
                iface: self.template_interface(iface),
                method: method.clone(),
                receiver: self.relocate_operand(receiver),
                type_args: type_args.iter().map(|t| self.template(t)).collect(),
            },
            Rvalue::MakeVirtualFunction {
                self_ty,
                iface,
                method,
                type_args,
            } => Rvalue::MakeVirtualFunction {
                self_ty: self.template(self_ty),
                iface: self.template_interface(iface),
                method: method.clone(),
                type_args: type_args.iter().map(|a| self.relocate_operand(a)).collect(),
            },
            Rvalue::VirtualFieldAccess {
                iface,
                receiver,
                field_index,
                field,
            } => Rvalue::VirtualFieldAccess {
                iface: self.template_interface(iface),
                receiver: self.relocate_operand(receiver),
                field_index: *field_index,
                field: field.clone(),
            },
            Rvalue::MakeGenericFunction {
                func,
                type_arg_templates,
            } => Rvalue::MakeGenericFunction {
                func: self.func(*func),
                type_arg_templates: type_arg_templates
                    .iter()
                    .map(|t| self.template(t))
                    .collect(),
            },
            Rvalue::MakeGenericFunctionFromValue {
                value,
                type_arg_templates,
            } => Rvalue::MakeGenericFunctionFromValue {
                value: self.relocate_operand(value),
                type_arg_templates: type_arg_templates
                    .iter()
                    .map(|t| self.template(t))
                    .collect(),
            },
            Rvalue::LoadType {
                template,
                scoped_ty,
            } => Rvalue::LoadType {
                template: self.template(template),
                scoped_ty: scoped_ty.as_deref().map(|ty| Box::new(self.runtime_ty(ty))),
            },
            Rvalue::CurrentPackage => Rvalue::CurrentPackage,
        }
    }

    fn relocate_operand(&self, op: &Operand) -> Operand {
        match op {
            Operand::Copy(p) => Operand::Copy(p.clone()),
            Operand::Move(p) => Operand::Move(p.clone()),
            Operand::Constant(c) => Operand::Constant(self.relocate_constant(c)),
        }
    }

    fn relocate_constant(&self, c: &Constant) -> Constant {
        match c {
            Constant::Int(v) => Constant::Int(*v),
            Constant::Bigint(v) => Constant::Bigint(v.clone()),
            Constant::Float(v) => Constant::Float(*v),
            Constant::String(v) => Constant::String(v.clone()),
            Constant::Bool(v) => Constant::Bool(*v),
            Constant::Null => Constant::Null,
            Constant::OmittedArg => Constant::OmittedArg,
            Constant::Function(id) => Constant::Function(self.func(*id)),
            Constant::GlobalItem(id) => Constant::GlobalItem(self.global(*id)),
            Constant::GlobalInitializer(id) => Constant::GlobalInitializer(self.func(*id)),
            Constant::GenericFunction { func, type_args } => Constant::GenericFunction {
                func: self.func(*func),
                type_args: type_args.iter().map(|t| self.realized_ty(t)).collect(),
            },
            Constant::EnumVariant { enum_ref, index } => Constant::EnumVariant {
                enum_ref: self.type_def(*enum_ref),
                index: *index,
            },
        }
    }
}
