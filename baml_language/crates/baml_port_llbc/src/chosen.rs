//! References chosen between places, `let r = if c { &mut a } else { &mut b }`,
//! to values BAML copies. A reference is a copy of its value, so a number kept
//! next to it tells which local it refers to, and a write through it goes
//! there as well.

use crate::cx::Cx;
use crate::ir::{Block, Expr, LocalId, Origin, Stmt};
use crate::lower::Lower;
use charon_lib::ast::llbc_ast::{ExprBody, Statement, StatementKind};
use charon_lib::ast::{
    AggregateKind, BodyVisitable, BorrowKind, IntTy, IntegerTy, Operand, Place, PlaceKind,
    ProjectionElem, Rvalue, ScalarTy, Ty, TyKind,
};
use std::collections::{BTreeMap, BTreeSet};

/// A local that is such a reference, or a tuple with one at an index.
type Slot = (LocalId, Option<usize>);

/// What a reference is made from.
#[derive(Clone, Copy)]
enum Source {
    /// A borrow of this local.
    Of(LocalId),
    Slot(Slot),
    Other,
}

fn slot(cx: &Cx, p: &Place) -> Option<Slot> {
    cx.copied_target(&p.ty)?;
    if let Some(l) = p.as_local() {
        return Some((l.index(), None));
    }
    let (of, e) = p.as_projection()?;
    match e {
        ProjectionElem::Field(_, i) => Some((of.as_local()?.index(), Some(i.index()))),
        _ => None,
    }
}

fn used(o: &Operand) -> Option<&Place> {
    match o {
        Operand::Move(p) | Operand::Copy(p, _) | Operand::Read(p) => Some(p),
        Operand::Const(_) => None,
    }
}

/// The slots a value of type `t` in the local `l` has.
fn slots_of(cx: &Cx, l: LocalId, t: &Ty) -> Vec<Slot> {
    if cx.copied_target(t).is_some() {
        return vec![(l, None)];
    }
    let TyKind::Adt(r) = t.kind() else {
        return vec![];
    };
    if !r.is_tuple() {
        return vec![];
    }
    (r.generics.types.iter().enumerate())
        .filter(|(_, t)| cx.copied_target(t).is_some())
        .map(|(i, _)| (l, Some(i)))
        .collect()
}

/// The slots `dest = value` sets, and what each gets.
fn moves(cx: &Cx, dest: &Place, value: &Rvalue) -> Vec<(Slot, Source)> {
    let from = |o: &Operand| match used(o).and_then(|p| slot(cx, p)) {
        Some(s) => Source::Slot(s),
        None => Source::Other,
    };
    let Some(l) = dest.as_local() else {
        return slot(cx, dest)
            .map(|s| (s, Source::Other))
            .into_iter()
            .collect();
    };
    let to = slots_of(cx, l.index(), &dest.ty);
    let each = |source: &dyn Fn(Slot) -> Source| to.iter().map(|s| (*s, source(*s))).collect();
    match value {
        Rvalue::Ref {
            place,
            kind: BorrowKind::Mut | BorrowKind::TwoPhaseMut,
            ..
        } => {
            let source = match (&place.kind, place.as_local()) {
                (_, Some(of)) => Source::Of(of.index()),
                (PlaceKind::Projection(b), _) if b.1 == ProjectionElem::Deref => {
                    slot(cx, &b.0).map_or(Source::Other, Source::Slot)
                }
                _ => Source::Other,
            };
            each(&|_| source)
        }
        Rvalue::Aggregate(AggregateKind::Adt(r, ..), fields) if r.is_tuple() => {
            each(&|(_, i)| i.map_or(Source::Other, |i| from(&fields[i])))
        }
        Rvalue::Use(o, _) if matches!(to.as_slice(), [(_, None)]) => each(&|_| from(o)),
        Rvalue::Use(o, _) => match used(o).and_then(Place::as_local) {
            Some(of) => each(&|(_, i)| Source::Slot((of.index(), i))),
            None => each(&|_| Source::Other),
        },
        _ => each(&|_| Source::Other),
    }
}

/// The locals each chosen reference that is written through may refer to, and
/// those of every reference it comes from.
fn chosen(cx: &Cx, body: &ExprBody) -> BTreeMap<Slot, BTreeSet<LocalId>> {
    let mut from: BTreeMap<Slot, Vec<Source>> = BTreeMap::new();
    let mut written: BTreeSet<Slot> = BTreeSet::new();
    body.body.dyn_visit_in_body(|s: &Statement| match &s.kind {
        StatementKind::Assign(dest, value) => {
            for (to, source) in moves(cx, dest, value) {
                from.entry(to).or_default().push(source);
            }
            if let PlaceKind::Projection(b) = &dest.kind
                && b.1 == ProjectionElem::Deref
            {
                written.extend(slot(cx, &b.0));
            }
        }
        StatementKind::Call { call, dest, .. } => {
            if let Some(l) = dest.as_local() {
                for to in slots_of(cx, l.index(), &dest.ty) {
                    from.entry(to).or_default().push(Source::Other);
                }
            }
            written.extend(call.args.iter().filter_map(|a| slot(cx, used(a)?)));
        }
        _ => {}
    });
    let mut out = BTreeMap::new();
    for s in written {
        let Some(found) = reached(&from, s) else {
            continue;
        };
        if found.1.len() > 1 {
            for s in found.0 {
                if let Some((_, of)) = reached(&from, s) {
                    out.insert(s, of);
                }
            }
        }
    }
    out
}

/// The references `s` comes from, with itself, and the locals they borrow.
fn reached(
    from: &BTreeMap<Slot, Vec<Source>>,
    s: Slot,
) -> Option<(BTreeSet<Slot>, BTreeSet<LocalId>)> {
    let (mut slots, mut of) = (BTreeSet::from([s]), BTreeSet::new());
    let mut work = vec![s];
    while let Some(s) = work.pop() {
        for source in from.get(&s)? {
            match *source {
                Source::Of(l) => {
                    of.insert(l);
                }
                Source::Slot(s) => {
                    if slots.insert(s) {
                        work.push(s);
                    }
                }
                Source::Other => return None,
            }
        }
    }
    Some((slots, of))
}

/// What tells the local a reference refers to.
#[derive(Clone)]
pub(crate) struct Choice {
    which: Expr,
    of: BTreeSet<LocalId>,
}

fn number(l: LocalId) -> Expr {
    Expr::int(l as i128)
}

impl Lower<'_, '_> {
    pub(crate) fn find_chosen(&mut self, body: &ExprBody) {
        let small = TyKind::Scalar(ScalarTy::Integer(IntegerTy::Signed(IntTy::I32))).into_ty();
        for (s, of) in chosen(self.cx, body) {
            let which = match of.first() {
                Some(l) if of.len() == 1 => number(*l),
                _ => Expr::Local(self.fresh(Some("which".into()), small.clone(), Origin::Temp)),
            };
            self.chosen.insert(s, Choice { which, of });
        }
    }

    /// Notes which locals the references that `dest = value` sets refer to.
    pub(crate) fn chosen_moved(&mut self, dest: &Place, value: &Rvalue, out: &mut Block) {
        if self.chosen.is_empty() {
            return;
        }
        for (to, source) in moves(self.cx, dest, value) {
            let Some(Expr::Local(which)) = self.chosen.get(&to).map(|c| &c.which) else {
                continue;
            };
            let value = match source {
                Source::Of(l) => number(l),
                Source::Slot(s) => self.chosen[&s].which.clone(),
                Source::Other => unreachable!("where a chosen reference comes from is known"),
            };
            out.push(Stmt::Set(*which, value));
        }
    }

    /// Stores `e` through the chosen reference `p`, if it is one.
    pub(crate) fn chosen_written(&mut self, p: &Expr, e: &Expr, out: &mut Block) -> bool {
        let Expr::Local(l) = p else {
            return false;
        };
        let Some(Choice { which, of }) = self.chosen.get(&(*l, None)).cloned() else {
            return false;
        };
        out.push(Stmt::Set(*l, e.clone()));
        let mut stores = of.iter().rev().map(|of| {
            let store = Stmt::Set(*of, Expr::Local(*l));
            (Expr::bin("==", which.clone(), number(*of)), vec![store])
        });
        let (_, mut store) = stores.next().expect("a choice between locals");
        for (is, first) in stores {
            store = vec![Stmt::If(is, first, store)];
        }
        out.extend(store);
        true
    }
}
