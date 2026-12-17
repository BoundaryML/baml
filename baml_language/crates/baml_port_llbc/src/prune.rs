//! Keeps what the crates the port is of reach. Each crate they depend on is
//! translated whole, and most of it is code nothing here calls: dropping it
//! before anything else looks at the crate saves the time and the memory
//! every later step would spend on it.

use crate::visit::VisitOnce;
use charon_lib::ast::{
    FunDeclId, GlobalDeclId, ItemId, PathElem, TraitDeclId, TraitImplId, TranslatedCrate,
    TypeDeclId,
};
use std::collections::{BTreeSet, HashSet};

/// The traits whose impls the language uses without naming them: drop glue,
/// copies, and what may cross threads.
const IMPLICIT: [&str; 4] = [
    "core::ops::drop::Drop",
    "core::marker::Copy",
    "core::marker::Send",
    "core::marker::Sync",
];

/// Leaves out of `k` what no item of the crates `roots` reaches. An
/// implementation is reached once its trait and every type it names are,
/// or, for a trait of [`IMPLICIT`], once those types are.
pub(crate) fn to_roots(k: &mut TranslatedCrate, roots: &BTreeSet<String>) {
    let kept = reached(k, roots);
    let gone: Vec<ItemId> = k
        .all_items_with_ids()
        .map(|(id, _)| id)
        .filter(|id| !kept.contains(id))
        .collect();
    for id in gone {
        match id {
            ItemId::Type(id) => {
                k.type_decls.remove(id);
            }
            ItemId::Fun(id) => {
                k.fun_decls.remove(id);
            }
            ItemId::Global(id) => {
                k.global_decls.remove(id);
            }
            ItemId::TraitDecl(id) => {
                k.trait_decls.remove(id);
                k.assoc_item_names.remove(id);
            }
            ItemId::TraitImpl(id) => {
                k.trait_impls.remove(id);
            }
        }
    }
    k.item_names.retain(|id, _| kept.contains(id));
    k.short_names.retain(|id, _| kept.contains(id));
}

fn reached(k: &TranslatedCrate, roots: &BTreeSet<String>) -> HashSet<ItemId> {
    let of_root = |id: &ItemId| {
        matches!(k.item_names.get(id).and_then(|n| n.first()),
            Some(PathElem::Ident(krate, _)) if roots.contains(krate.as_str()))
    };
    let mut kept: HashSet<ItemId> = HashSet::new();
    let mut work: Vec<ItemId> = k
        .all_items_with_ids()
        .map(|(id, _)| id)
        .filter(of_root)
        .chain(k.entry_point.iter().map(|f| ItemId::Fun(f.id)))
        .collect();
    let implicit: HashSet<TraitDeclId> = k
        .trait_decls
        .iter()
        .filter(|d| IMPLICIT.contains(&path(k, ItemId::TraitDecl(d.def_id)).as_str()))
        .map(|d| d.def_id)
        .collect();
    let impls: Vec<(TraitImplId, TraitDeclId, Vec<TypeDeclId>)> = k
        .trait_impls
        .iter()
        .map(|imp| {
            let mut types = vec![];
            imp.impl_trait.visit_once(|t: &TypeDeclId| types.push(*t));
            (imp.def_id, imp.impl_trait.id, types)
        })
        .collect();
    loop {
        while let Some(id) = work.pop() {
            if !kept.insert(id) {
                continue;
            }
            let Some(item) = k.get_item(id) else {
                continue;
            };
            let mut uses = vec![];
            item.dyn_visit(|i: &TypeDeclId| uses.push(ItemId::Type(*i)));
            item.dyn_visit(|i: &FunDeclId| uses.push(ItemId::Fun(*i)));
            item.dyn_visit(|i: &GlobalDeclId| uses.push(ItemId::Global(*i)));
            item.dyn_visit(|i: &TraitDeclId| uses.push(ItemId::TraitDecl(*i)));
            item.dyn_visit(|i: &TraitImplId| uses.push(ItemId::TraitImpl(*i)));
            work.extend(uses.into_iter().filter(|u| !kept.contains(u)));
        }
        let types_kept =
            |types: &[TypeDeclId]| types.iter().all(|t| kept.contains(&ItemId::Type(*t)));
        work.extend(
            impls
                .iter()
                .filter(|(imp, _, _)| !kept.contains(&ItemId::TraitImpl(*imp)))
                .filter(|(_, tr, types)| {
                    types_kept(types)
                        && (implicit.contains(tr) || kept.contains(&ItemId::TraitDecl(*tr)))
                })
                .map(|(imp, _, _)| ItemId::TraitImpl(*imp)),
        );
        if work.is_empty() {
            return kept;
        }
    }
}

/// The identifiers of the path of `id`, as `core::ops::drop::Drop`.
fn path(k: &TranslatedCrate, id: ItemId) -> String {
    let Some(name) = k.item_names.get(&id) else {
        return String::new();
    };
    let idents = name.elems().filter_map(|e| match e {
        PathElem::Ident(s, _) => Some(s.as_str()),
        _ => None,
    });
    idents.collect::<Vec<_>>().join("::")
}
