//! Associated types an interface declaration defines in terms of themselves.
//!
//! An interface says what an associated type is in two places: a default
//! (`type A = int[]`) and a binding on a `requires` target
//! (`requires H<X = Self.Y>`). Neither may lead back to itself:
//!
//! ```baml
//! interface D { type A = Self.A[]; }
//! interface K requires H<X = Self.X[]> {}
//! ```
//!
//! These are found from names alone, before any of the types are lowered,
//! because lowering one of them reads the others. The ones found are reported
//! at the declaration and lower to the error type.

use std::collections::{BTreeSet, HashMap, HashSet};

use baml_base::Name;
use baml_compiler2_hir::{
    loc::{DeclRef, InterfaceLoc},
    type_ref::{TypeRefId, TypeRefKind, TypeRefStore},
};

use super::{MemberNamespace, interface_declares_member, resolve_ref_to_interface_name};
use crate::extern_loc::InterfaceRef;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CyclicSelfReferences {
    /// The associated types whose default leads back to itself.
    pub defaults: BTreeSet<Name>,
    /// The bindings on `requires` targets that lead back to themselves, each
    /// by its target's position in the `requires` list and its name.
    pub requires: BTreeSet<(usize, Name)>,
}

#[salsa::tracked(returns(ref))]
pub fn cyclic_self_references<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
) -> CyclicSelfReferences {
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    let package = baml_compiler2_hir::file_package::file_package(db, interface.file(db));
    let package_items = baml_compiler2_hir::package::package_items(db, package.root);
    let resolve = |target: TypeRefId| {
        resolve_ref_to_interface_name(
            db,
            &data.type_refs,
            target,
            package_items,
            &package.namespace_path,
        )
        .and_then(|head| crate::layout::interface_ref_of(db, &head))
    };
    let declared = |name: &Name| {
        data.associated_types
            .iter()
            .any(|assoc| assoc.name == *name)
    };

    let defaults: HashMap<Name, HashSet<Name>> = data
        .associated_types
        .iter()
        .filter_map(|assoc| Some((assoc.name.clone(), assoc.default?)))
        .map(|(name, default)| {
            let uses = self_projections(&data.type_refs, default)
                .into_iter()
                .filter(|used| match used.interface {
                    None => declared(&used.member),
                    Some(through) => resolve(through) == Some(DeclRef::Source(interface)),
                })
                .map(|used| used.member)
                .collect();
            (name, uses)
        })
        .collect();
    let with_default: HashSet<Name> = defaults.keys().cloned().collect();
    let defaults = defaults
        .into_iter()
        .map(|(name, uses)| (name, uses.intersection(&with_default).cloned().collect()))
        .collect();

    // What `Self.X` stands for depends on every `requires` target that leads
    // to a declaration of `X`, all its bindings included. So the cycles are
    // cycles of targets.
    let closures: Vec<Vec<InterfaceRef<'db>>> = data
        .requires
        .iter()
        .map(|&target| {
            resolve(target).map_or_else(Vec::new, |interface| {
                crate::layout::interface_requires_closure(db, interface)
            })
        })
        .collect();
    let mut uses: Vec<(usize, Name, HashSet<usize>)> = Vec::new();
    for (index, &target) in data.requires.iter().enumerate() {
        let TypeRefKind::Path {
            associated_type_bindings,
            ..
        } = &data.type_refs[target].kind
        else {
            continue;
        };
        for binding in associated_type_bindings {
            let mut targets = HashSet::new();
            for used in self_projections(&data.type_refs, binding.ty) {
                let through = used.interface.map(resolve);
                if through.is_none() && declared(&used.member) {
                    continue;
                }
                let leads_to = |interface: &InterfaceRef<'db>| match through {
                    Some(through) => through == Some(*interface),
                    None => interface_declares_member(
                        db,
                        &crate::layout::interface_head(db, *interface),
                        &used.member,
                        MemberNamespace::Type,
                    ),
                };
                targets.extend(
                    closures
                        .iter()
                        .enumerate()
                        .filter(|(_, closure)| closure.iter().any(leads_to))
                        .map(|(index, _)| index),
                );
            }
            uses.push((index, binding.name.clone(), targets));
        }
    }
    let mut graph: HashMap<usize, HashSet<usize>> = (0..data.requires.len())
        .map(|index| (index, HashSet::new()))
        .collect();
    for (index, _, targets) in &uses {
        graph.entry(*index).or_default().extend(targets);
    }
    let cycles = baml_type::decl_cycles::cycles(&graph);
    let requires = uses
        .into_iter()
        .filter(|(index, _, targets)| {
            cycles
                .iter()
                .any(|cycle| cycle.contains(index) && cycle.iter().any(|on| targets.contains(on)))
        })
        .map(|(index, name, _)| (index, name))
        .collect();

    CyclicSelfReferences {
        defaults: baml_type::decl_cycles::cycles(&defaults)
            .into_iter()
            .flatten()
            .collect(),
        requires,
    }
}

/// `Self.member`, or `(Self as interface).member`.
struct SelfProjection {
    interface: Option<TypeRefId>,
    member: Name,
}

fn self_projections(store: &TypeRefStore, ty: TypeRefId) -> Vec<SelfProjection> {
    let mut found = Vec::new();
    collect_self_projections(store, ty, &mut found);
    found
}

fn collect_self_projections(store: &TypeRefStore, ty: TypeRefId, found: &mut Vec<SelfProjection>) {
    let mut each = |ids: &mut dyn Iterator<Item = TypeRefId>| {
        for id in ids {
            collect_self_projections(store, id, found);
        }
    };
    match &store[ty].kind {
        TypeRefKind::Path {
            path,
            generic_args,
            associated_type_bindings,
        } => {
            each(&mut generic_args.iter().copied());
            each(&mut associated_type_bindings.iter().map(|binding| binding.ty));
            if let [head, member, ..] = path.segments()
                && head.as_str() == "Self"
            {
                found.push(SelfProjection {
                    interface: None,
                    member: member.clone(),
                });
            }
        }
        TypeRefKind::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => {
            each(&mut std::iter::once(*base).chain(*interface));
            if let TypeRefKind::Path { path, .. } = &store[*base].kind
                && let [only] = path.segments()
                && only.as_str() == "Self"
            {
                found.push(SelfProjection {
                    interface: *interface,
                    member: member.clone(),
                });
            }
        }
        TypeRefKind::Optional { inner } | TypeRefKind::List { inner } => {
            each(&mut std::iter::once(*inner));
        }
        TypeRefKind::Map { key, value } => each(&mut [*key, *value].into_iter()),
        TypeRefKind::Union { variants: items } | TypeRefKind::Tuple { elements: items } => {
            each(&mut items.iter().copied());
        }
        TypeRefKind::Function {
            params,
            ret,
            throws,
        } => each(
            &mut params
                .iter()
                .map(|param| param.ty)
                .chain(std::iter::once(*ret))
                .chain(*throws),
        ),
        TypeRefKind::Int
        | TypeRefKind::Bigint
        | TypeRefKind::Float
        | TypeRefKind::String
        | TypeRefKind::Bool
        | TypeRefKind::Null
        | TypeRefKind::Never
        | TypeRefKind::Uint8Array
        | TypeRefKind::Literal { .. }
        | TypeRefKind::Unknown
        | TypeRefKind::Type
        | TypeRefKind::Error
        | TypeRefKind::Missing
        | TypeRefKind::Infer => {}
    }
}
