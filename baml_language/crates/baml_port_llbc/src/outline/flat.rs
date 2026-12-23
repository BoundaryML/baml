//! The statements of a body in one list, with what an attempt at an outline
//! asks of each, so that an attempt reads the list and not the body.

use std::any::Any;
use std::collections::{BTreeSet, HashMap};
use std::convert::Infallible;
use std::ops::ControlFlow;
use std::rc::Rc;

use charon_lib::ast::llbc_ast as llbc;
use charon_lib::ast::{BodyVisitable, LocalId, Ty, VisitBody};
use derive_generic_visitor::Visitor;

enum Kind {
    Loop,
    Switch,
    /// The local dropped whole, with the type of it.
    Drop(Option<(usize, Ty)>),
    /// A storage marker.
    Marker,
    Other,
}

struct Stmt {
    id: llbc::StatementId,
    kind: Kind,
    /// One past the last statement nested in this one: the statements of a
    /// body are in the order they are met in, outermost first.
    end: usize,
    /// The locals it mentions outside the statements nested in it.
    locals: Vec<usize>,
}

/// Every statement of a body, nested ones included.
#[derive(Default)]
pub(super) struct Flat {
    stmts: Vec<Stmt>,
    /// The statements being read, innermost last.
    open: Vec<usize>,
    /// See [`super::breaks_that_leave`].
    pub(super) leaving: BTreeSet<llbc::StatementId>,
    /// The way out of the function that starts with each statement that
    /// has one, and the one that follows each that has one after it.
    ways: HashMap<llbc::StatementId, (Option<Way>, Option<Way>)>,
}

/// The drops that run on a way out of the function, in turn: from a
/// statement to the `return`, with nothing between them but drops, storage
/// markers and drop flags. A drop can be a switch that only drops (see
/// [`super::only_drops`]).
type Way = Option<Rc<Dropped>>;

struct Dropped {
    drop: llbc::Statement,
    then: Way,
}

impl Visitor for Flat {
    type Break = Infallible;
}

impl VisitBody for Flat {
    fn visit<T: BodyVisitable>(&mut self, x: &T) -> ControlFlow<Infallible> {
        let any = x as &dyn Any;
        if let Some(s) = any.downcast_ref::<llbc::Statement>() {
            use llbc::StatementKind as K;
            let kind = match &s.kind {
                K::Loop(_) => Kind::Loop,
                K::Switch { .. } => Kind::Switch,
                K::Drop { place, .. } => {
                    let local = place.local_id().map(LocalId::index);
                    Kind::Drop(local.map(|l| (l, place.ty.clone())))
                }
                K::StorageLive(_) | K::StorageDead(_) => Kind::Marker,
                _ => Kind::Other,
            };
            let at = self.stmts.len();
            self.stmts.push(Stmt {
                id: s.id,
                kind,
                end: at,
                locals: vec![],
            });
            self.open.push(at);
            x.drive_body(self)?;
            self.open.pop();
            self.stmts[at].end = self.stmts.len();
            return ControlFlow::Continue(());
        }
        if let (Some(l), Some(at)) = (any.downcast_ref::<LocalId>(), self.open.last()) {
            self.stmts[*at].locals.push(l.index());
        }
        x.drive_body(self)
    }
}

/// What is outside the statements `taken` of a body.
pub(super) struct Outside {
    /// The locals mentioned by the statements outside, other than by a drop,
    /// which says only that a local ends there.
    pub locals: BTreeSet<usize>,
    /// The drops outside of a whole local, with the type of it.
    pub drops: Vec<(llbc::StatementId, usize, Ty)>,
}

impl Flat {
    pub(super) fn of(body: &llbc::Block) -> Flat {
        let mut flat = Flat::default();
        let ControlFlow::Continue(()) = VisitBody::visit(&mut flat, body);
        super::breaks_that_leave(body, false, &mut vec![], &mut flat.leaving);
        flat.find_ways(body, None, &mut vec![]);
        flat
    }

    /// Finds the ways out of the statements of `b`. `follows` is the way
    /// that follows `b`, and `loops` the one that follows each loop around
    /// it, the innermost last.
    fn find_ways(&mut self, b: &llbc::Block, follows: Option<Way>, loops: &mut Vec<Option<Way>>) {
        use llbc::StatementKind as K;
        let mut after = follows;
        for s in b.statements.iter().rev() {
            let from = match &s.kind {
                K::Return => Some(None),
                K::Break(n) => loops.iter().rev().nth(*n).cloned().flatten(),
                K::Drop { .. } => after.clone().map(|then| {
                    Some(Rc::new(Dropped {
                        drop: s.clone(),
                        then,
                    }))
                }),
                K::StorageLive(_) | K::StorageDead(_) | K::Nop => after.clone(),
                kind if super::sets_drop_flag(kind) => after.clone(),
                K::Loop(inner) => {
                    loops.push(after.clone());
                    self.find_ways(inner, None, loops);
                    loops.pop();
                    None
                }
                K::Switch { branches, .. } => {
                    for branch in branches {
                        self.find_ways(branch, after.clone(), loops);
                    }
                    // One that only drops is a drop of what the function may
                    // still own.
                    let then = after.clone().filter(|_| super::only_drops(s));
                    then.map(|then| {
                        Some(Rc::new(Dropped {
                            drop: s.clone(),
                            then,
                        }))
                    })
                }
                _ => None,
            };
            if from.is_some() || after.is_some() {
                self.ways.insert(s.id, (from.clone(), after));
            }
            after = from;
        }
    }

    /// The drops on the way out of the function that starts with the
    /// statement `from`, when it has one.
    pub(super) fn way_from(&self, from: llbc::StatementId) -> Option<Vec<&llbc::Statement>> {
        Some(Self::drops(self.ways.get(&from)?.0.as_ref()?))
    }

    /// The same for the way that follows the statement `after`.
    pub(super) fn way_after(&self, after: llbc::StatementId) -> Option<Vec<&llbc::Statement>> {
        Some(Self::drops(self.ways.get(&after)?.1.as_ref()?))
    }

    fn drops(way: &Way) -> Vec<&llbc::Statement> {
        let mut out = vec![];
        let mut at = way;
        while let Some(dropped) = at {
            out.push(&dropped.drop);
            at = &dropped.then;
        }
        out
    }

    /// What is outside `taken`. The statements that are not outside are
    /// those taken, the storage markers, and what is nested in either. A
    /// statement outside mentions what it does itself: not what is in a
    /// branch of it or in its loop, and not what is in a statement nested
    /// in it that is not outside.
    pub(super) fn outside(&self, taken: &BTreeSet<llbc::StatementId>) -> Outside {
        let is_gone = |s: &Stmt| matches!(s.kind, Kind::Marker) || taken.contains(&s.id);
        let mut out = Outside {
            locals: BTreeSet::new(),
            drops: vec![],
        };
        let mut at = 0;
        while let Some(s) = self.stmts.get(at) {
            if is_gone(s) {
                at = s.end;
                continue;
            }
            match &s.kind {
                Kind::Loop | Kind::Drop(None) => {}
                Kind::Drop(Some((local, ty))) => out.drops.push((s.id, *local, ty.clone())),
                Kind::Switch => out.locals.extend(&s.locals),
                Kind::Marker | Kind::Other => {
                    out.locals.extend(&s.locals);
                    let mut nested = at + 1;
                    while nested < s.end {
                        let inner = &self.stmts[nested];
                        if is_gone(inner) {
                            nested = inner.end;
                        } else {
                            out.locals.extend(&inner.locals);
                            nested += 1;
                        }
                    }
                }
            }
            at += 1;
        }
        out
    }
}
