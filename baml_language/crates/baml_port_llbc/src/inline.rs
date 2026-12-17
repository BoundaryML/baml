//! The `Index` impls a crate has for lists, as in
//! `impl<T> IndexMut<StateID> for Vec<T>`, put where they are called. BAML
//! has no reference to a number in a list, so one that returns a `&mut` to it
//! can't be a function; and one that returns a `&` is not worth a call.

use std::collections::BTreeMap;

use charon_lib::ast::llbc_ast::{Block, ExprBody, Statement, StatementKind};
use charon_lib::ast::{
    AstVisitable, Body, FnOperand, FunDeclId, FunSource, LocalId, Operand, Place, Rvalue,
    TranslatedCrate, WithRetag,
};

use crate::cx::Cx;
use crate::inst;

/// The most calls that go one into another.
const DEPTH: usize = 4;

/// The body of `id` if it can be put where it is called.
fn inlined<'k>(cx: &Cx<'k>, id: FunDeclId) -> Option<&'k ExprBody> {
    let d = &cx.k.fun_decls[id];
    let FunSource::TraitImpl { trait_ref, .. } = &d.src else {
        return None;
    };
    if !matches!(
        cx.item_key(trait_ref.id).as_str(),
        "core::ops::index::Index" | "core::ops::index::IndexMut"
    ) {
        return None;
    }
    let Body::Structured(body) = &d.body else {
        return None;
    };
    let last = body.body.statements.len().checked_sub(1)?;
    let straight = (body.body.statements.iter().enumerate()).all(|(i, s)| match &s.kind {
        StatementKind::Assign(..)
        | StatementKind::Call { .. }
        | StatementKind::StorageLive(_)
        | StatementKind::StorageDead(_)
        | StatementKind::Assert { .. }
        | StatementKind::Nop => i < last,
        StatementKind::Return => i == last,
        _ => false,
    });
    straight.then_some(body)
}

/// What goes for the statement `s` of `body`, if it calls such a function.
fn expanded(cx: &Cx, s: &Statement, body: &mut ExprBody) -> Option<Vec<Statement>> {
    let StatementKind::Call { call, dest, .. } = &s.kind else {
        return None;
    };
    let FnOperand::Regular(f) = &call.func else {
        return None;
    };
    let (id, args) = inst::callee(cx, f)?;
    let callee = inlined(cx, id)?;
    let locals = inst::try_instantiate(callee.locals.clone(), &args)?;
    let block = inst::try_instantiate(callee.body.clone(), &args)?;
    let first = body.locals.locals.len();
    let renumbered = |l: LocalId| LocalId::new(first + l.index());
    for mut local in locals.locals {
        local.index = renumbered(local.index);
        local.name = None;
        body.locals.locals.push(local);
    }
    let place = |l: usize| {
        let l = LocalId::new(first + l);
        Place::new(l, body.locals.locals[l].ty.clone())
    };
    let assign = |to: Place, from: Operand| {
        let value = Rvalue::Use(from, WithRetag::No);
        Statement::new(s.span, StatementKind::Assign(to, Box::new(value)))
    };
    let mut out: Vec<Statement> = (call.args.iter().enumerate())
        .map(|(i, arg)| assign(place(i + 1), arg.clone()))
        .collect();
    out.extend(block.statements.into_iter().filter_map(|inner| {
        let mut kind = inner.kind;
        kind.dyn_visit_mut(|l: &mut LocalId| *l = renumbered(*l));
        match &mut kind {
            StatementKind::Return => return None,
            StatementKind::Call { on_unwind, .. } | StatementKind::Assert { on_unwind, .. } => {
                let resume = Statement::new(s.span, StatementKind::UnwindResume);
                **on_unwind = Block::new(s.span, vec![resume]);
            }
            _ => {}
        }
        Some(Statement::new(s.span, kind))
    }));
    out.push(assign((**dest).clone(), Operand::Move(place(0))));
    out[0].comments_before.clone_from(&s.comments_before);
    Some(out)
}

/// `body` with the calls put into it, if there are any.
fn rewritten(cx: &Cx, body: &ExprBody) -> Option<ExprBody> {
    let mut calls = false;
    body.body.dyn_visit(|s: &StatementKind| {
        if let StatementKind::Call { call, .. } = s
            && let FnOperand::Regular(f) = &call.func
        {
            calls |= inst::callee(cx, f).is_some_and(|(id, _)| inlined(cx, id).is_some());
        }
    });
    if !calls {
        return None;
    }
    let mut out = body.clone();
    let mut block = body.body.clone();
    block.dyn_visit_mut(|b: &mut Block| {
        for s in std::mem::take(&mut b.statements) {
            match expanded(cx, &s, &mut out) {
                Some(found) => b.statements.extend(found),
                None => b.statements.push(s),
            }
        }
    });
    out.body = block;
    Some(out)
}

pub(crate) fn rewrite(k: &mut TranslatedCrate) {
    for _ in 0..DEPTH {
        let cx = Cx::new(k);
        let found: BTreeMap<FunDeclId, ExprBody> = (k.fun_decls.iter())
            .filter(|d| d.item_meta.is_local)
            .filter_map(|d| match &d.body {
                Body::Structured(body) => Some((d.def_id, rewritten(&cx, body)?)),
                _ => None,
            })
            .collect();
        if found.is_empty() {
            return;
        }
        for (id, body) in found {
            k.fun_decls[id].body = Body::Structured(body);
        }
    }
}
