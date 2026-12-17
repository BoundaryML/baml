//! Puts each constant rustc promotes out of an expression back in front of
//! the statement that uses it. Charon gives them at the start of the block,
//! before what the source has first, such as the bindings of an arm.

use charon_lib::ast::llbc_ast::{Block, Statement, StatementKind as K};
use charon_lib::ast::{
    Body, BodyVisitable, GlobalDeclId, GlobalKind, Local, LocalId, Operand, Place, PlaceKind,
    Rvalue, TranslatedCrate,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn sink(k: &mut TranslatedCrate) {
    let constants: BTreeSet<GlobalDeclId> = k
        .global_decls
        .iter()
        .filter(|g| !matches!(g.global_kind, GlobalKind::Static { .. }))
        .map(|g| g.def_id)
        .collect();
    for d in k.fun_decls.iter_mut() {
        if let Body::Structured(body) = &mut d.body {
            let promoted = promoted(&body.body, &body.locals.locals, &constants);
            if !promoted.is_empty() {
                sink_in(&mut body.body, &promoted);
            }
        }
    }
}

/// The temporaries that only ever hold a constant, or a reference to one.
fn promoted<'l>(
    body: &Block,
    locals: impl IntoIterator<Item = &'l Local>,
    constants: &BTreeSet<GlobalDeclId>,
) -> BTreeSet<LocalId> {
    let temporaries: BTreeSet<LocalId> = locals
        .into_iter()
        .filter(|l| l.name.is_none())
        .map(|l| l.index)
        .collect();
    let mut sets: BTreeMap<LocalId, Option<Rvalue>> = BTreeMap::new();
    let mut set = |p: &Place, value: Option<&Rvalue>| {
        if let Some(l) = p.local_id() {
            let value = value.filter(|_| matches!(p.kind, PlaceKind::Local(_)));
            sets.entry(l)
                .and_modify(|v| *v = None)
                .or_insert(value.cloned());
        }
    };
    body.dyn_visit_in_body(|s: &K| match s {
        K::Assign(p, value) => set(p, Some(value)),
        K::Call { dest, .. } => set(dest, None),
        _ => {}
    });
    let mut out = BTreeSet::new();
    loop {
        let is_constant = |p: &Place| match &p.kind {
            PlaceKind::Local(l) => out.contains(l),
            PlaceKind::Global(g) => constants.contains(&g.id),
            PlaceKind::Projection(..) => false,
        };
        let more: Vec<LocalId> = sets
            .iter()
            .filter(|(l, _)| temporaries.contains(*l) && !out.contains(*l))
            .filter(|(_, value)| match value {
                Some(Rvalue::Use(Operand::Const(_), ..)) => true,
                Some(
                    Rvalue::Use(Operand::Copy(p, _) | Operand::Move(p) | Operand::Read(p), ..)
                    | Rvalue::Ref { place: p, .. },
                ) => is_constant(p),
                _ => false,
            })
            .map(|(l, _)| *l)
            .collect();
        if more.is_empty() {
            return out;
        }
        out.extend(more);
    }
}

fn sink_in(b: &mut Block, promoted: &BTreeSet<LocalId>) {
    for i in (0..b.statements.len()).rev() {
        let set = match &mut b.statements[i].kind {
            K::Assign(
                Place {
                    kind: PlaceKind::Local(l),
                    ..
                },
                _,
            ) if promoted.contains(l) => *l,
            K::Loop(inner) => {
                sink_in(inner, promoted);
                continue;
            }
            K::Switch { branches, .. } => {
                for b in branches.iter_mut() {
                    sink_in(b, promoted);
                }
                continue;
            }
            _ => continue,
        };
        let rest = &b.statements[i + 1..];
        if let Some(uses) = rest.iter().position(|s| mentions(s, set)) {
            b.statements[i..=i + uses].rotate_left(1);
        }
    }
}

fn mentions(s: &Statement, l: LocalId) -> bool {
    let mut found = false;
    s.dyn_visit_in_body(|p: &Place| found |= p.kind == PlaceKind::Local(l));
    found
}
