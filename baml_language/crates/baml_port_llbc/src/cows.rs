//! Which `Cow` a value is. BAML holds a `Cow` as what it borrows or owns, so
//! a `match` that does something else for an `Owned` needs a flag next to
//! the value. A local a `match` looks at has one where every value it gets
//! is a `Cow` made there or the result of a function of the crate's own,
//! and such a function returns the flag after its result.

use crate::cx::{Adt, Cx};
use crate::ir::{Expr, Lit, Stmt};
use crate::lower::Lower;
use charon_lib::ast::llbc_ast::{ExprBody, Statement, StatementKind};
use charon_lib::ast::{
    AggregateKind, Body, BodyVisitable, Call, FnOperand, FunDecl, FunDeclId, FunSource, Operand,
    Place, Rvalue, SwitchScrutinee, Ty,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn is_cow(cx: &Cx, t: &Ty) -> bool {
    matches!(cx.adt_of(t), Some((Adt::Foreign(key), _)) if key == "alloc::borrow::Cow")
        && !matches!(t.kind(), charon_lib::ast::TyKind::Ref(..))
}

/// Where a local gets a `Cow` from.
enum Source {
    Made,
    Local(usize),
    Call(FunDeclId),
    Unknown,
}

fn local(p: &Place) -> Option<usize> {
    p.as_local().map(charon_lib::ast::LocalId::index)
}

/// What gives each local of `body` that holds a `Cow` its values.
fn sources(cx: &Cx, body: &ExprBody) -> BTreeMap<usize, Vec<Source>> {
    let mut out: BTreeMap<usize, Vec<Source>> = BTreeMap::new();
    for l in body
        .locals
        .locals
        .iter()
        .skip(1)
        .take(body.locals.arg_count)
    {
        out.insert(l.index.index(), vec![Source::Unknown]);
    }
    body.body.dyn_visit_in_body(|s: &Statement| {
        let (dest, source) = match &s.kind {
            StatementKind::Assign(dest, value) => {
                let source = match &**value {
                    Rvalue::Aggregate(AggregateKind::Adt(..), _) => Source::Made,
                    Rvalue::Use(Operand::Move(p) | Operand::Copy(p, _), _) => {
                        local(p).map_or(Source::Unknown, Source::Local)
                    }
                    _ => Source::Unknown,
                };
                (dest, source)
            }
            StatementKind::Call { call, dest, .. } => (
                &**dest,
                callee(cx, call).map_or(Source::Unknown, Source::Call),
            ),
            _ => return,
        };
        if let Some(l) = local(dest)
            && is_cow(cx, &dest.ty)
        {
            out.entry(l).or_default().push(source);
        }
    });
    out
}

/// The function `call` runs, if it is one that can return a flag.
fn callee(cx: &Cx, call: &Call) -> Option<FunDeclId> {
    let FnOperand::Regular(f) = &call.func else {
        return None;
    };
    let id = cx.local_callee(f)?;
    let d = &cx.k.fun_decls[id];
    (matches!(d.body, Body::Structured(_))
        && !matches!(
            d.src,
            FunSource::TraitImpl { .. } | FunSource::TraitDefault { .. }
        )
        && is_cow(cx, &d.signature.output)
        && cx.in_out(id).is_empty())
    .then_some(id)
}

/// The locals of `body` that a `match` tells the variant of.
fn matched(cx: &Cx, body: &ExprBody) -> Vec<usize> {
    let mut out = vec![];
    body.body.dyn_visit_in_body(|s: &SwitchScrutinee| {
        if let SwitchScrutinee::Discriminant(p) = s
            && is_cow(cx, &p.ty)
        {
            out.extend(local(p));
        }
    });
    out
}

/// The locals the flags of `wanted` come from, themselves included, and the
/// functions that return one. `None` when a value's flag is not known.
fn traced(
    sources: &BTreeMap<usize, Vec<Source>>,
    wanted: usize,
) -> Option<(BTreeSet<usize>, BTreeSet<FunDeclId>)> {
    let (mut locals, mut fns) = (BTreeSet::from([wanted]), BTreeSet::new());
    let mut next = vec![wanted];
    while let Some(l) = next.pop() {
        for source in sources.get(&l)? {
            match source {
                Source::Made => {}
                Source::Local(from) => {
                    if locals.insert(*from) {
                        next.push(*from);
                    }
                }
                Source::Call(f) => {
                    fns.insert(*f);
                }
                Source::Unknown => return None,
            }
        }
    }
    Some((locals, fns))
}

impl Cx<'_> {
    fn structured(&self, id: FunDeclId) -> Option<&ExprBody> {
        match &self.k.fun_decls.get(id)?.body {
            Body::Structured(body) => Some(body),
            _ => None,
        }
    }

    /// Whether the port of `id` returns the flag of its `Cow` after it.
    pub(crate) fn returns_flag(&self, id: FunDeclId) -> bool {
        self.flagged
            .get_or_init(|| {
                let matched = |d: &FunDecl| match &d.body {
                    Body::Structured(body) if d.item_meta.is_local => matched(self, body),
                    _ => vec![],
                };
                self.facts
                    .flagged
                    .of(self.k, matched, |fns| self.flagged(fns))
            })
            .contains(&id)
    }

    /// The functions that return a flag, given the locals of each that a
    /// `match` tells the variant of.
    fn flagged(
        &self,
        matched: &mut dyn Iterator<Item = (&FunDecl, &Vec<usize>)>,
    ) -> BTreeSet<FunDeclId> {
        let mut out = BTreeSet::new();
        let mut next: Vec<(FunDeclId, Vec<usize>)> = matched
            .filter(|(_, matched)| !matched.is_empty())
            .map(|(d, matched)| (d.def_id, matched.clone()))
            .collect();
        while let Some((id, wanted)) = next.pop() {
            let Some(body) = self.structured(id) else {
                continue;
            };
            let sources = sources(self, body);
            for l in wanted {
                let Some((_, fns)) = traced(&sources, l) else {
                    continue;
                };
                for f in fns {
                    if out.insert(f) {
                        next.push((f, vec![0]));
                    }
                }
            }
        }
        // One gives a flag only if its result comes from what it
        // makes and from others that give one.
        loop {
            let gives = |f: &FunDeclId| {
                let Some(body) = self.structured(*f) else {
                    return false;
                };
                traced(&sources(self, body), 0)
                    .is_some_and(|(_, fns)| fns.iter().all(|g| out.contains(g)))
            };
            let cannot: Vec<FunDeclId> = out.iter().copied().filter(|f| !gives(f)).collect();
            if cannot.is_empty() {
                return out;
            }
            for f in cannot {
                out.remove(&f);
            }
        }
    }
}

/// The locals of `body` that need a flag, for the function `id` or a body
/// that is no function of its own.
pub(crate) fn flagged(cx: &Cx, body: &ExprBody, id: Option<FunDeclId>) -> BTreeSet<usize> {
    let mut wanted = matched(cx, body);
    if id.is_some_and(|id| cx.returns_flag(id)) {
        wanted.push(0);
    }
    if wanted.is_empty() {
        return BTreeSet::new();
    }
    let sources = sources(cx, body);
    wanted
        .into_iter()
        .filter_map(|l| traced(&sources, l))
        .filter(|(_, fns)| fns.iter().all(|f| cx.returns_flag(*f)))
        .flat_map(|(locals, _)| locals)
        .collect()
}

impl Lower<'_, '_> {
    /// The flag that says whether the `Cow` in the local `held` is `Owned`.
    pub(crate) fn cow_flag(&self, held: &Expr) -> Option<crate::ir::LocalId> {
        let Expr::Local(l) = held else {
            return None;
        };
        match self.companions.get(l)?[..] {
            [flag] => Some(flag),
            _ => None,
        }
    }

    /// Sets the flag of the `Cow` in `dest` after an assignment of `value`.
    pub(crate) fn flag_cow(&mut self, dest: &Place, value: &Rvalue, out: &mut Vec<Stmt>) {
        let Some([flag]) = local(dest)
            .and_then(|l| self.companions.get(&l))
            .map(Vec::as_slice)
        else {
            return;
        };
        let owned = match value {
            Rvalue::Aggregate(AggregateKind::Adt(_, variant, _), _) => {
                Expr::Lit(Lit::Bool(variant.is_some_and(|v| v.index() == 1)))
            }
            Rvalue::Use(Operand::Move(p) | Operand::Copy(p, _), _) => {
                let from = local(p).and_then(|l| self.companions.get(&l)?.first());
                from.map_or_else(
                    || self.cx.hole("whether a `Cow` is `Owned`"),
                    |l| Expr::Local(*l),
                )
            }
            _ => self.cx.hole("whether a `Cow` is `Owned`"),
        };
        out.push(Stmt::Set(*flag, owned));
    }
}
