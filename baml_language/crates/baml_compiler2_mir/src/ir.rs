//! MIR data structures (re-exported from `baml_bcu`) and canonical type helpers.

use baml_base::Span;
pub use baml_bcu::{
    BcuFileId, BcuModule, BcuSpan, FuncId, FuncKey, GlobalId, GlobalRef as BcuGlobalRef, LocalFunc,
    LocalGlobal, LocalTypeDecl, LocalTypeDef, SymbolTable, TableEntry, TypeDefId, TypeDefRef,
    mir::*,
};
use baml_type::DeclName;

/// A point where lowering could not produce code for a CHECKED program: what
/// the checker recorded and what lowering finds disagree, which is a compiler
/// bug and never a user error (lowering runs only on a program with no
/// errors). A function or initializer that hits one has no MIR — lowering
/// answers with this instead, and the compile fails.
#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct MirInternalError {
    pub message: String,
    /// The source being lowered when the inconsistency was found.
    pub span: Option<Span>,
}

impl std::fmt::Display for MirInternalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for MirInternalError {}

/// Compiler-internal runtime type headed by [`DeclName`] (for `Facts` subtype
/// queries, dispatch resolution, and contract checking).
pub(crate) type DeclRuntimeTy = baml_type::RuntimeTy<DeclName>;

/// The union of `members` as one type, in its [canonical spelling](canonical_ty).
#[cfg(test)]
pub(crate) fn union_of<'db>(
    lookup: &(impl crate::BcuLookup<'db> + ?Sized),
    members: impl IntoIterator<Item = RuntimeTy>,
) -> RuntimeTy {
    canonical_ty(lookup, RuntimeTy::union(members))
}

/// The union of `DeclName`-headed `members`, in its [canonical spelling](canonical_decl_ty).
pub(crate) fn decl_union_of(
    db: &dyn crate::Db,
    members: impl IntoIterator<Item = DeclRuntimeTy>,
) -> DeclRuntimeTy {
    canonical_decl_ty(db, DeclRuntimeTy::union(members))
}

/// Zero-allocation check for whether `ty` contains any `Union` node at any depth.
fn contains_union<N: Clone>(ty: &baml_type::RuntimeTy<N>) -> bool {
    use baml_type::RuntimeTy as RT;
    match ty {
        RT::Union(_) => true,
        RT::List(inner) => contains_union(inner),
        RT::Map { key, value } => contains_union(key) || contains_union(value),
        RT::Tuple(elems) => elems.iter().any(contains_union),
        RT::Class(_, args) => args.iter().any(contains_union),
        RT::Interface(_, args, assoc) => {
            args.iter().any(contains_union) || assoc.iter().any(|(_, t)| contains_union(t))
        }
        RT::Function {
            params,
            ret,
            throws,
        } => {
            params.iter().any(|p| contains_union(&p.ty))
                || contains_union(ret)
                || contains_union(throws)
        }
        RT::Future(ok, err) => contains_union(ok) || contains_union(err),
        RT::AssociatedTypeProjection {
            base, interface, ..
        } => {
            contains_union(base)
                || interface.generics.iter().any(contains_union)
                || interface
                    .associated_types
                    .iter()
                    .any(|(_, t)| contains_union(t))
        }
        RT::Int
        | RT::Bigint
        | RT::Float
        | RT::String
        | RT::Bool
        | RT::Null
        | RT::Uint8Array
        | RT::Literal(..)
        | RT::Enum(_)
        | RT::EnumVariant(..)
        | RT::Type
        | RT::Resource
        | RT::PromptAst
        | RT::TypeAlias(_)
        | RT::TypeVar(_)
        | RT::Unknown
        | RT::Never => false,
    }
}

/// Read-only recursive walk collecting every `Ty::TypeAlias` head in `ty`,
/// once each, without cloning the surrounding `Ty` tree.
fn collect_aliases<N: Clone + PartialEq>(ty: &baml_type::Ty<N>, names: &mut Vec<N>) {
    use baml_type::Ty;
    match ty {
        Ty::TypeAlias(name) => {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
        Ty::List(inner) => collect_aliases(inner, names),
        Ty::Map { key, value } => {
            collect_aliases(key, names);
            collect_aliases(value, names);
        }
        Ty::Union(members) | Ty::Tuple(members) => {
            for member in members {
                collect_aliases(member, names);
            }
        }
        Ty::Class(_, args) => {
            for arg in args {
                collect_aliases(arg, names);
            }
        }
        Ty::Interface(_, args, assoc) => {
            for arg in args {
                collect_aliases(arg, names);
            }
            for (_, t) in assoc {
                collect_aliases(t, names);
            }
        }
        Ty::Function {
            params,
            ret,
            throws,
        } => {
            for param in params {
                collect_aliases(&param.ty, names);
            }
            collect_aliases(ret, names);
            collect_aliases(throws, names);
        }
        Ty::Future(ok, err) => {
            collect_aliases(ok, names);
            collect_aliases(err, names);
        }
        Ty::AssociatedTypeProjection {
            base, interface, ..
        } => {
            collect_aliases(base, names);
            for arg in &interface.generics {
                collect_aliases(arg, names);
            }
            for (_, t) in &interface.associated_types {
                collect_aliases(t, names);
            }
        }
        Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Uint8Array
        | Ty::Literal(..)
        | Ty::Enum(_)
        | Ty::EnumVariant(..)
        | Ty::Type
        | Ty::Resource
        | Ty::PromptAst
        | Ty::TypeVar(_)
        | Ty::Unknown
        | Ty::Error
        | Ty::Never => {}
    }
}

/// Canonical spelling of a [`DeclRuntimeTy`], folding recursive aliases and
/// normalizing union members in derived order.
pub(crate) fn canonical_decl_ty(db: &dyn crate::Db, ty: DeclRuntimeTy) -> DeclRuntimeTy {
    use baml_type::{Ty, normalize::TypeContext};

    fn canonical(ty: &Ty<DeclName>, folds: &[(DeclName, Vec<Ty<DeclName>>)]) -> Ty<DeclName> {
        baml_type::unify::rewrite_ty(ty, &mut |node| {
            let Ty::Union(members) = node else {
                return None;
            };
            let mut flat: Vec<Ty<DeclName>> = Vec::new();
            for member in members.iter().map(|member| canonical(member, folds)) {
                let parts = match member {
                    Ty::Union(parts) => parts.into_vec(),
                    member => vec![member],
                };
                for part in parts {
                    if !matches!(part, Ty::Never) && !flat.contains(&part) {
                        flat.push(part);
                    }
                }
            }
            if flat.iter().any(|member| matches!(member, Ty::Unknown)) {
                return Some(Ty::Unknown);
            }
            // The aliases the union holds: one that is a member, and one whose
            // definition's members are all held, as members or by another
            // held alias. Found to a fixed point over what is held, so the
            // answer does not depend on the order the aliases are tried in.
            let mut held: Vec<(Ty<DeclName>, &[Ty<DeclName>])> = Vec::new();
            let mut cover = flat.clone();
            loop {
                let before = held.len();
                for (name, definition) in folds {
                    let alias = Ty::TypeAlias(name.clone());
                    if held.iter().any(|(other, _)| *other == alias) {
                        continue;
                    }
                    if cover.contains(&alias)
                        || definition.iter().all(|member| cover.contains(member))
                    {
                        cover.push(alias.clone());
                        cover.extend(definition.iter().cloned());
                        held.push((alias, definition));
                    }
                }
                if held.len() == before {
                    break;
                }
            }
            // A held alias stands for its definition's members. In the order
            // of types, so that of two aliases that hold each other the
            // first stays.
            held.sort();
            for (alias, _) in &held {
                if !flat.contains(alias) {
                    flat.push(alias.clone());
                }
            }
            for (alias, definition) in &held {
                if flat.contains(alias) {
                    flat.retain(|member| member == alias || !definition.contains(member));
                }
            }
            flat.sort();
            Some(match flat.len() {
                0 => Ty::Never,
                1 => flat.pop().expect("one member"),
                _ => Ty::Union(flat.into()),
            })
        })
    }

    if !contains_union(&ty) {
        return ty;
    }

    let ty = Ty::from(ty);
    let mut alias_names: Vec<DeclName> = Vec::new();
    collect_aliases(&ty, &mut alias_names);
    let folds: Vec<(DeclName, Vec<Ty<DeclName>>)> = if alias_names.is_empty() {
        Vec::new()
    } else {
        let facts = baml_compiler2_hir_ty::facts::Facts::new(db);
        alias_names
            .into_iter()
            .filter_map(|alias_name| {
                let Ty::Union(members) = canonical(&facts.alias_def(&alias_name)?, &[]) else {
                    return None;
                };
                Some((alias_name, members.into_vec()))
            })
            .collect()
    };
    DeclRuntimeTy::try_from(&canonical(&ty, &folds))
        .expect("respelling a run-time type's unions keeps it a run-time type")
}

/// `ty` in the one spelling every local MIR declares has: each union, at
/// any depth, flat, without repeats or `never`, with its members in the
/// derived order of types, `never` when it has none, its member when it has
/// one, and `unknown` when one of them is `unknown` (as the checker reads
/// such a union). A recursive alias is spelled by its name: a union that
/// holds every member of the alias's definition holds the alias instead
/// (the checker unfolds one when it narrows), and a member the alias holds
/// is not repeated beside it.
pub fn canonical_ty<'db>(
    lookup: &(impl crate::BcuLookup<'db> + ?Sized),
    ty: RuntimeTy,
) -> RuntimeTy {
    use baml_type::{Ty, normalize::TypeContext};

    struct AliasFold {
        alias: TypeDefId,
        /// Whether every member of the alias's definition is present in this
        /// module's type table. If `false`, no union in this module can hold
        /// all members of the definition, though existing members are still
        /// absorbed when the alias itself is present.
        all_members_in_module: bool,
        members: Vec<Ty<TypeDefId>>,
    }

    #[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
    enum HeadSortKey {
        Resolved(DeclName),
        Unresolved(TypeDefId),
    }

    fn canonical<'db>(
        ty: &Ty<TypeDefId>,
        folds: &[AliasFold],
        lookup: &(impl crate::BcuLookup<'db> + ?Sized),
    ) -> Ty<TypeDefId> {
        baml_type::unify::rewrite_ty(ty, &mut |node| {
            let Ty::Union(members) = node else {
                return None;
            };
            let mut flat: Vec<Ty<TypeDefId>> = Vec::new();
            for member in members
                .iter()
                .map(|member| canonical(member, folds, lookup))
            {
                let parts = match member {
                    Ty::Union(parts) => parts.into_vec(),
                    member => vec![member],
                };
                for part in parts {
                    if !matches!(part, Ty::Never) && !flat.contains(&part) {
                        flat.push(part);
                    }
                }
            }
            if flat.iter().any(|member| matches!(member, Ty::Unknown)) {
                return Some(Ty::Unknown);
            }
            // The aliases the union holds: one that is a member, and one whose
            // definition's members are all held, as members or by another
            // held alias. Found to a fixed point over what is held, so the
            // answer does not depend on the order the aliases are tried in.
            let mut held: Vec<(Ty<TypeDefId>, &[Ty<TypeDefId>])> = Vec::new();
            let mut cover = flat.clone();
            loop {
                let before = held.len();
                for fold in folds {
                    let alias = Ty::TypeAlias(fold.alias);
                    if held.iter().any(|(other, _)| *other == alias) {
                        continue;
                    }
                    let all_covered = fold.all_members_in_module
                        && fold.members.iter().all(|member| cover.contains(member));
                    if cover.contains(&alias) || all_covered {
                        cover.push(alias.clone());
                        cover.extend(fold.members.iter().cloned());
                        held.push((alias, &fold.members));
                    }
                }
                if held.len() == before {
                    break;
                }
            }
            // A held alias stands for its definition's members. In canonical
            // DeclName order, so that of two aliases that hold each other the
            // first stays.
            if held.len() > 1 {
                held.sort_by_cached_key(|(alias, _)| {
                    alias.map_heads(&mut |id: &TypeDefId| match lookup.resolve_type_def(*id) {
                        Some(decl) => HeadSortKey::Resolved(decl),
                        None => HeadSortKey::Unresolved(*id),
                    })
                });
            }
            for (alias, _) in &held {
                if !flat.contains(alias) {
                    flat.push(alias.clone());
                }
            }
            for (alias, definition) in &held {
                if flat.contains(alias) {
                    flat.retain(|member| member == alias || !definition.contains(member));
                }
            }
            // Sort by canonical `DeclName` identity (matching `canonical_decl_ty`
            // and `baml_type::normalize`) rather than module-local `TypeDefId`
            // numbers so union order is invariant under import interning order
            // and parallel per-function lowering.
            if flat.len() > 1 {
                flat.sort_by_cached_key(|member| {
                    member.map_heads(&mut |id: &TypeDefId| match lookup.resolve_type_def(*id) {
                        Some(decl) => HeadSortKey::Resolved(decl),
                        None => HeadSortKey::Unresolved(*id),
                    })
                });
            }
            Some(match flat.len() {
                0 => Ty::Never,
                1 => flat.pop().expect("one member"),
                _ => Ty::Union(flat.into()),
            })
        })
    }

    fn canonical_decl(ty: &Ty<DeclName>) -> Ty<DeclName> {
        baml_type::unify::rewrite_ty(ty, &mut |node| {
            let Ty::Union(members) = node else {
                return None;
            };
            let mut flat: Vec<Ty<DeclName>> = Vec::new();
            for member in members.iter().map(canonical_decl) {
                let parts = match member {
                    Ty::Union(parts) => parts.into_vec(),
                    member => vec![member],
                };
                for part in parts {
                    if !matches!(part, Ty::Never) && !flat.contains(&part) {
                        flat.push(part);
                    }
                }
            }
            if flat.iter().any(|member| matches!(member, Ty::Unknown)) {
                return Some(Ty::Unknown);
            }
            flat.sort();
            Some(match flat.len() {
                0 => Ty::Never,
                1 => flat.pop().expect("one member"),
                _ => Ty::Union(flat.into()),
            })
        })
    }

    if !contains_union(&ty) {
        return ty;
    }

    let ty = Ty::from(ty);
    let mut alias_ids: Vec<TypeDefId> = Vec::new();
    collect_aliases(&ty, &mut alias_ids);
    let folds: Vec<AliasFold> = if alias_ids.is_empty() {
        Vec::new()
    } else {
        let facts = baml_compiler2_hir_ty::facts::Facts::new(lookup.db());
        alias_ids
            .into_iter()
            .filter_map(|alias_id| {
                let decl = lookup.resolve_type_def(alias_id)?;
                let Ty::Union(decl_members) = canonical_decl(&facts.alias_def(&decl)?) else {
                    return None;
                };
                let mut all_members_in_module = true;
                let mut mapped = Vec::with_capacity(decl_members.len());
                for member in &decl_members {
                    if let Some(m) = try_map_ty_to_ids(member, lookup) {
                        mapped.push(canonical(&m, &[], lookup));
                    } else {
                        all_members_in_module = false;
                    }
                }
                Some(AliasFold {
                    alias: alias_id,
                    all_members_in_module,
                    members: mapped,
                })
            })
            .collect()
    };
    RuntimeTy::try_from(&canonical(&ty, &folds, lookup))
        .expect("respelling a run-time type's unions keeps it a run-time type")
}

/// Try to map every `DeclName` head in `ty` to an already-interned `TypeDefId`.
/// Returns `None` if any head is not present in `lookup`.
fn try_map_ty_to_ids<'db>(
    ty: &baml_type::Ty<DeclName>,
    lookup: &(impl crate::BcuLookup<'db> + ?Sized),
) -> Option<baml_type::Ty<TypeDefId>> {
    let mut missing = false;
    let mapped = ty.map_heads(&mut |decl: &DeclName| {
        lookup.find_type_def(decl).unwrap_or_else(|| {
            missing = true;
            TypeDefId::new(u32::MAX)
        })
    });
    (!missing).then_some(mapped)
}
