//! Statics that can change while the program runs, such as an `AtomicBool`.
//! Each must exist once. So ported code refers to the one BAML value by name,
//! and when code kept in Rust reaches the static too, everything that reads or
//! writes it stays in Rust (see `Blocker::Static`).

use crate::boundary::{field_types, frozen_through};
use crate::cx::{Adt, Cx};
use crate::outline::Outline;
use crate::visit::VisitOnce;
use charon_lib::ast::{
    Body, ConstantExprKind, FnOperand, FnPtr, FnPtrKind, FunDecl, FunDeclId, GlobalDecl,
    GlobalDeclId, GlobalKind, Ty, TyKind, TypeDeclRef,
};
use charon_lib::llbc_ast::StatementKind;
use std::collections::{BTreeMap, BTreeSet};

/// The statics whose value, or a value the initializer stores behind a
/// reference or a trait object, can change.
pub(crate) fn changing(cx: &Cx) -> BTreeSet<GlobalDeclId> {
    let changes = |g: &&GlobalDecl| {
        let GlobalKind::Static { is_mut, .. } = g.global_kind else {
            return false;
        };
        if is_mut || !frozen_through(cx, &g.ty) {
            return crate::lower::std_global(&cx.key(&g.item_meta.name)).is_none();
        }
        initializer(g)
            .and_then(|f| cx.k.fun_decls.get(f))
            .is_some_and(|f| match &f.body {
                Body::Structured(b) => b.locals.locals.iter().any(|l| !frozen_through(cx, &l.ty)),
                _ => false,
            })
    };
    let globals = cx.k.global_decls.iter();
    globals.filter(changes).map(|g| g.def_id).collect()
}

/// Whether `g` is a `OnceLock` that one function gives its value, the same
/// way each time: by `get_or_init` with a closure that captures nothing and
/// names no changing static. Two of them never differ, as with a `LazyLock`.
fn same_everywhere(
    cx: &Cx,
    g: GlobalDeclId,
    named: &BTreeMap<FunDeclId, BTreeSet<GlobalDeclId>>,
) -> bool {
    let TyKind::Adt(once) = cx.k.global_decls[g].ty.kind() else {
        return false;
    };
    if !cx.item_key(once.id).ends_with("::OnceLock")
        || !once.generics.types.iter().all(|t| frozen_through(cx, t))
    {
        return false;
    }
    let mut users = named.iter().filter(|(_, globals)| globals.contains(&g));
    let (Some((user, _)), None) = (users.next(), users.next()) else {
        return false;
    };
    let d = &cx.k.fun_decls[*user];
    let Body::Structured(body) = &d.body else {
        return false;
    };
    // The function's own name starts that of each closure in it.
    let inside = |f: &FunDeclId| {
        let mut of = cx.k.fun_decls[*f].item_meta.name.elems();
        d.item_meta.name.elems().all(|e| of.next() == Some(e))
    };
    if named
        .iter()
        .any(|(f, globals)| inside(f) && globals.iter().any(|other| *other != g))
    {
        return false;
    }
    let holds_it = |t: &Ty| {
        let mut found = false;
        t.visit_once(|r: &TypeDeclRef| found |= r.id == once.id);
        found
    };
    let captures = |t: &Ty| match t.kind() {
        TyKind::Adt(r) => !matches!(cx.adt(r), Adt::Closure) || !field_types(cx, r.id).is_empty(),
        _ => true,
    };
    let mut only_gets = !holds_it(&d.signature.output);
    crate::outline::each_in(&body.body, &mut |s| {
        if let StatementKind::Call { call, .. } = &s.kind
            && call.args.iter().any(|a| holds_it(a.ty()))
        {
            only_gets &= matches!(&call.func, FnOperand::Regular(f)
                if matches!(&*f.kind, FnPtrKind::Fun(id)
                    if cx.item_key(*id).ends_with("::get_or_init")))
                && call.args.get(1).is_some_and(|a| !captures(a.ty()));
        }
    });
    only_gets
}

fn initializer(g: &GlobalDecl) -> Option<FunDeclId> {
    match g.value.kind() {
        ConstantExprKind::Call(f, _) => f.kind.as_fun().copied(),
        _ => None,
    }
}

/// The local functions that name each changing static, its initializer
/// included: when that runs in Rust, so does everything else. `globals` has
/// the globals each function names.
pub(crate) fn readers(
    cx: &Cx,
    fns: &[&FunDecl],
    globals: &BTreeMap<FunDeclId, BTreeSet<GlobalDeclId>>,
) -> BTreeMap<GlobalDeclId, BTreeSet<FunDeclId>> {
    let changing = cx.changing_statics();
    let mut named: BTreeMap<FunDeclId, BTreeSet<GlobalDeclId>> = BTreeMap::new();
    for (f, globals) in globals {
        let globals: BTreeSet<GlobalDeclId> = globals.intersection(changing).copied().collect();
        if !globals.is_empty() {
            named.insert(*f, globals);
        }
    }
    let shared: Vec<GlobalDeclId> = changing
        .iter()
        .copied()
        .filter(|g| !same_everywhere(cx, *g, &named))
        .collect();
    let mut out: BTreeMap<GlobalDeclId, BTreeSet<FunDeclId>> = BTreeMap::new();
    for d in fns {
        let globals = named.get(&d.def_id);
        for g in shared
            .iter()
            .filter(|g| globals.is_some_and(|n| n.contains(g)))
        {
            out.entry(*g).or_default().insert(d.def_id);
        }
    }
    for (g, readers) in &mut out {
        readers.extend(cx.k.global_decls.get(*g).and_then(initializer));
    }
    out
}

/// The functions and statics the outlined statements of `d` name.
pub(crate) fn outlined(
    cx: &Cx,
    d: &FunDecl,
    outlines: &[Outline],
) -> (BTreeSet<FunDeclId>, BTreeSet<GlobalDeclId>) {
    let (mut fns, mut globals) = (BTreeSet::new(), BTreeSet::new());
    if let Body::Structured(body) = &d.body {
        crate::outline::each_in(&body.body, &mut |s| {
            if outlines.iter().any(|o| o.stmts.contains(&s.id)) {
                s.visit_once(|f: &FunDeclId| {
                    fns.insert(*f);
                });
                s.visit_once(|f: &FnPtr| fns.extend(crate::inst::callee(cx, f).map(|(f, _)| f)));
                s.visit_once(|g: &GlobalDeclId| {
                    globals.insert(*g);
                });
            }
        });
    }
    (fns, globals)
}
