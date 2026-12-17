//! Checked arithmetic Charon leaves as a call to `add_with_overflow` and an
//! assert on its flag. Charon folds the two into one operation when the
//! assert comes right after the call; rustc puts a reborrow between them for
//! `captured += x` in a closure.

use charon_lib::ast::llbc_ast::{ExprBody, Statement, StatementKind};
use charon_lib::ast::{
    Assert, BinOp, Body, BodyVisitable, BuiltinAssertKind, FnOperand, FnPtrKind, FunDeclId,
    LocalId, Operand, OverflowMode, Place, ProjectionElem, Rvalue, TranslatedCrate,
};
use std::collections::BTreeMap;

/// Makes each such call whose result nothing else uses a plain operation.
pub(crate) fn fold(k: &mut TranslatedCrate) {
    let ops: BTreeMap<FunDeclId, BinOp> = k
        .fun_decls
        .iter()
        .filter_map(|d| {
            let Body::Intrinsic { name, .. } = &d.body else {
                return None;
            };
            let op = match name.as_str() {
                "add_with_overflow" => BinOp::Add(OverflowMode::Panic),
                "sub_with_overflow" => BinOp::Sub(OverflowMode::Panic),
                "mul_with_overflow" => BinOp::Mul(OverflowMode::Panic),
                _ => return None,
            };
            Some((d.def_id, op))
        })
        .collect();
    if ops.is_empty() {
        return;
    }
    for d in k.fun_decls.iter_mut() {
        if let Body::Structured(body) = &mut d.body {
            fold_body(body, &ops);
        }
    }
}

#[derive(Default)]
struct Uses {
    mentions: usize,
    values: usize,
    checks: usize,
}

fn fold_body(body: &mut ExprBody, ops: &BTreeMap<FunDeclId, BinOp>) {
    let mut calls: BTreeMap<LocalId, Uses> = BTreeMap::new();
    body.body.dyn_visit_in_body(|s: &Statement| {
        if let Some((local, _)) = checked_call(s, ops)
            && !body.locals.is_return_or_arg(local)
        {
            calls.insert(local, Uses::default());
        }
    });
    if calls.is_empty() {
        return;
    }
    body.body.dyn_visit_in_body(|p: &Place| {
        if let Some(uses) = p.as_local().and_then(|l| calls.get_mut(&l)) {
            uses.mentions += 1;
        } else if let Some(uses) = field(p, 0).and_then(|l| calls.get_mut(&l)) {
            uses.values += 1;
        }
    });
    body.body.dyn_visit_in_body(|s: &Statement| {
        if let Some(uses) = overflow_check(s).and_then(|l| calls.get_mut(&l)) {
            uses.checks += 1;
        }
    });
    // The call's destination is the one mention that is neither.
    calls.retain(|_, u| u.checks == 1 && u.mentions == u.values + u.checks + 1);

    body.body.dyn_visit_in_body_mut(|s: &mut Statement| {
        if let Some((local, op)) = checked_call(s, ops)
            && calls.contains_key(&local)
            && let StatementKind::Call { call, dest, .. } = &s.kind
            && let [left, right] = call.args.as_slice()
        {
            let ty = left.ty().clone();
            body.locals.locals[local].ty = ty.clone();
            let dest = Place {
                ty,
                ..(**dest).clone()
            };
            let value = Rvalue::BinaryOp(op, left.clone(), right.clone());
            s.kind = StatementKind::Assign(dest, Box::new(value));
        } else if overflow_check(s).is_some_and(|l| calls.contains_key(&l)) {
            s.kind = StatementKind::Nop;
        }
    });
    body.body.dyn_visit_in_body_mut(|p: &mut Place| {
        if let Some(local) = field(p, 0)
            && calls.contains_key(&local)
        {
            *p = body.locals.place_for_var(local);
        }
    });
}

/// The local `s` assigns the result of a checked operation to.
fn checked_call(s: &Statement, ops: &BTreeMap<FunDeclId, BinOp>) -> Option<(LocalId, BinOp)> {
    let StatementKind::Call { call, dest, .. } = &s.kind else {
        return None;
    };
    let FnOperand::Regular(f) = &call.func else {
        return None;
    };
    let FnPtrKind::Fun(id) = &*f.kind else {
        return None;
    };
    Some((dest.as_local()?, *ops.get(id)?))
}

/// The local whose overflow flag `s` asserts is unset.
fn overflow_check(s: &Statement) -> Option<LocalId> {
    let StatementKind::Assert { assert, .. } = &s.kind else {
        return None;
    };
    match &**assert {
        Assert {
            cond: Operand::Move(flag),
            expected: false,
            check_kind: Some(BuiltinAssertKind::Overflow(..)),
            ..
        } => field(flag, 1),
        _ => None,
    }
}

/// The local `p` is field `i` of.
fn field(p: &Place, i: usize) -> Option<LocalId> {
    match p.as_projection()? {
        (base, ProjectionElem::Field(None, f)) if f.index() == i => base.as_local(),
        _ => None,
    }
}
