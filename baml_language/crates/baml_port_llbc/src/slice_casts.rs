//! Slices made from the parts of another, as in
//! `unsafe { slice::from_raw_parts(xs.as_ptr().cast::<StateID>(), xs.len()) }`.
//!
//! When the items of both are the same in BAML (see
//! [`crate::newtypes::scalars`]), so are the slices. A slice of the bytes of
//! numbers is a list of its own, made where the cast is.

use std::collections::{BTreeMap, BTreeSet};

use charon_lib::ast::llbc_ast::{ExprBody, StatementKind};
use charon_lib::ast::{
    BinOp, Body, BodyVisitable, Call, CastKind, FnOperand, LocalId, Operand, Place, PlaceKind,
    ProjectionElem, Rvalue, TranslatedCrate, Ty, TypeDeclId, UnOp,
};

use crate::cx::Cx;
use crate::names::std_key;
use crate::newtypes::{Recast, recast};
use crate::sizes::number;

/// Each local of a body that has one definition, with it.
type Defs = BTreeMap<LocalId, Def>;

#[derive(Clone)]
enum Def {
    Value(Rvalue),
    Call(String, Vec<Operand>),
    /// More than one.
    Many,
}

fn local(o: &Operand) -> Option<LocalId> {
    match o {
        Operand::Copy(p, _) | Operand::Move(p) => p.as_local(),
        Operand::Read(_) | Operand::Const(_) => None,
    }
}

fn callee(cx: &Cx, call: &Call) -> String {
    match &call.func {
        FnOperand::Regular(f) => std_key(cx, f),
        FnOperand::Dynamic(..) => String::new(),
    }
}

fn defs(cx: &Cx, body: &ExprBody) -> Defs {
    let mut out = Defs::new();
    body.body.dyn_visit_in_body(|s: &StatementKind| {
        let (dest, def) = match s {
            StatementKind::Assign(dest, value) => (dest, Def::Value((**value).clone())),
            StatementKind::Call { call, dest, .. } => {
                let name = callee(cx, call);
                (&**dest, Def::Call(name, call.args.clone()))
            }
            _ => return,
        };
        if let Some(l) = dest.as_local() {
            out.entry(l).and_modify(|d| *d = Def::Many).or_insert(def);
        }
    });
    out
}

/// What the slice `l` is made from, through moves and reborrows.
fn root(defs: &Defs, mut l: LocalId) -> LocalId {
    while let Some(Def::Value(value)) = defs.get(&l) {
        let from = match value {
            Rvalue::Use(o, ..) => local(o),
            Rvalue::Ref { place, .. } => match place.as_projection() {
                Some((base, ProjectionElem::Deref)) => base.as_local(),
                _ => None,
            },
            _ => None,
        };
        match from {
            Some(from) => l = from,
            None => break,
        }
    }
    l
}

/// The slice whose items the pointer `o` is to, with the locals between.
fn pointed(defs: &Defs, o: &Operand) -> Option<(Operand, Vec<LocalId>)> {
    let mut through = vec![];
    let mut at = local(o)?;
    loop {
        through.push(at);
        let next = match defs.get(&at)? {
            Def::Value(
                Rvalue::Use(o, ..) | Rvalue::UnaryOp(UnOp::Cast(CastKind::RawPtr(_)), o),
            ) => o,
            Def::Call(name, args) if name.ends_with("::cast") => args.first()?,
            Def::Call(name, args)
                if name.ends_with("::as_ptr") || name.ends_with("::as_mut_ptr") =>
            {
                return Some((args.first()?.clone(), through));
            }
            _ => return None,
        };
        at = local(next)?;
    }
}

/// Whether `o` is the length of the slice `of`, times the number of items a
/// cast makes of each of its own.
fn measures(cx: &Cx, defs: &Defs, o: &Operand, of: LocalId, times: i128) -> bool {
    let Some(def) = local(o).and_then(|l| defs.get(&l)) else {
        return false;
    };
    match def {
        Def::Value(Rvalue::Use(o, ..)) => measures(cx, defs, o, of, times),
        Def::Value(Rvalue::BinaryOp(BinOp::Mul(_), len, size)) => {
            times != 1 && constant(cx, size) == Some(times) && measures(cx, defs, len, of, 1)
        }
        Def::Call(name, args) => {
            let slice = args.first().and_then(local);
            times == 1 && name == "[T]::len" && slice.is_some_and(|l| root(defs, l) == of)
        }
        _ => false,
    }
}

/// A number written out, or a constant that is the size of a type.
fn constant(cx: &Cx, o: &Operand) -> Option<i128> {
    let place = match o {
        Operand::Const(c) => return number(c),
        Operand::Copy(p, _) | Operand::Move(p) | Operand::Read(p) => p,
    };
    let PlaceKind::Global(g) = &place.kind else {
        return None;
    };
    let global = cx.k.global_decls.get(g.id)?;
    let Body::Structured(body) = &cx.k.fun_decls.get(global.init_fun_id()?)?.body else {
        return None;
    };
    let mut found = None;
    body.body.dyn_visit_in_body(|s: &StatementKind| {
        if let StatementKind::Call { call, dest, .. } = s
            && dest.as_local() == Some(LocalId::ZERO)
            && let FnOperand::Regular(f) = &call.func
            && std_key(cx, f) == "core::mem::size_of"
        {
            found = f
                .generics
                .types
                .iter()
                .next()
                .and_then(|t| cx.size_of(t, true));
        }
    });
    found
}

/// The casts of `body`: the local each `from_raw_parts` defines, with the
/// slice it gives the items of, and the locals of the pointers between.
fn casts(cx: &Cx, body: &ExprBody) -> Vec<(LocalId, Operand, Vec<LocalId>)> {
    let mut made = vec![];
    body.body.dyn_visit_in_body(|s: &StatementKind| {
        if let StatementKind::Call { call, dest, .. } = s
            && callee(cx, call).starts_with("core::slice::raw::from_raw_parts")
            && let (Some(to), [pointer, len]) = (dest.as_local(), call.args.as_slice())
        {
            made.push((to, pointer.clone(), len.clone()));
        }
    });
    if made.is_empty() {
        return vec![];
    }
    let defs = defs(cx, body);
    let found = made.into_iter().filter_map(|(to, pointer, len)| {
        let (slice, through) = pointed(&defs, &pointer)?;
        let times = match recast(cx, slice.ty(), &body.locals.locals[to].ty)? {
            Recast::Bytes(size) => size,
            Recast::Same => 1,
            _ => return None,
        };
        let of = root(&defs, local(&slice)?);
        measures(cx, &defs, &len, of, times).then_some((to, slice, through))
    });
    found.collect()
}

/// Makes each such cast in the functions of `k` one of the slice itself.
pub(crate) fn rewrite(k: &mut TranslatedCrate, scalars: &BTreeSet<TypeDeclId>) {
    let mut cx = Cx::new(k);
    cx.scalars.clone_from(scalars);
    let found: Vec<_> = k
        .fun_decls
        .iter()
        .filter(|d| d.item_meta.is_local)
        .filter_map(|d| match &d.body {
            Body::Structured(body) => Some((d.def_id, casts(&cx, body))),
            _ => None,
        })
        .filter(|(_, casts)| !casts.is_empty())
        .collect();
    for (id, casts) in found {
        let Body::Structured(body) = &mut k.fun_decls[id].body else {
            unreachable!("only those with a body have casts");
        };
        let pointers: BTreeSet<LocalId> = casts.iter().flat_map(|c| c.2.clone()).collect();
        let types = body.locals.locals.clone();
        body.body.dyn_visit_in_body_mut(|s: &mut StatementKind| {
            let dest = match s {
                StatementKind::Assign(dest, _) => dest.as_local(),
                StatementKind::Call { dest, .. } => dest.as_local(),
                _ => None,
            };
            let Some(dest) = dest else {
                return;
            };
            if pointers.contains(&dest) {
                *s = StatementKind::Nop;
            } else if let Some((_, slice, _)) = casts.iter().find(|c| c.0 == dest) {
                let to = types[dest].ty.clone();
                let cast = UnOp::Cast(CastKind::RawPtr(to.clone()));
                let value = Rvalue::UnaryOp(cast, slice.clone());
                *s = StatementKind::Assign(Place::new(dest, to), Box::new(value));
            }
        });
        for l in pointers {
            body.locals.locals[l].ty = Ty::mk_unit();
        }
    }
}
