//! Keeps what the workspace's members reach. Each crate they depend on is
//! translated whole, and most of it is code nothing here calls: dropping it
//! before anything else looks at the crate saves the time and the memory
//! every later step would spend on it.

use charon_lib::ast::{
    AstVisitable, FunDeclId, GlobalDeclId, ItemId, PathElem, TraitDeclId, TraitImplId,
    TranslatedCrate, TypeDeclId,
};
use std::collections::{BTreeSet, HashSet};

/// Leaves out of `k` what no item of the crates `members` reaches. An
/// implementation is reached once every type it names is, as nothing names
/// a `Drop` that runs, or when it names none, once its trait is.
pub(crate) fn to_members(k: &mut TranslatedCrate, members: &BTreeSet<String>) {
    let kept = reached(k, members);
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

fn reached(k: &TranslatedCrate, members: &BTreeSet<String>) -> HashSet<ItemId> {
    let of_member = |id: &ItemId| {
        matches!(k.item_names.get(id).and_then(|n| n.first()),
            Some(PathElem::Ident(krate, _)) if members.contains(krate.as_str()))
    };
    let mut kept: HashSet<ItemId> = HashSet::new();
    let mut work: Vec<ItemId> = k
        .all_items_with_ids()
        .map(|(id, _)| id)
        .filter(of_member)
        .chain(k.entry_point.iter().map(|f| ItemId::Fun(f.id)))
        .collect();
    let impls: Vec<(TraitImplId, TraitDeclId, Vec<TypeDeclId>)> = k
        .trait_impls
        .iter()
        .map(|imp| {
            let mut types = vec![];
            imp.impl_trait.dyn_visit(|t: &TypeDeclId| types.push(*t));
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
                        && (!types.is_empty() || kept.contains(&ItemId::TraitDecl(*tr)))
                })
                .map(|(imp, _, _)| ItemId::TraitImpl(*imp)),
        );
        if work.is_empty() {
            return kept;
        }
    }
}
