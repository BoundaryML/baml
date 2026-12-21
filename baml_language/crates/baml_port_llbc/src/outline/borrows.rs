//! What the locals that a run of statements leaves to the rest of the
//! function may borrow from. An outline is a function of its own: a local
//! its statements declare ends with it, where in the function it lasted for
//! the block. So nothing the outline returns, or leaves in what it was
//! lent, may borrow from such a local. Bodies have no lifetimes left, so
//! this follows the values: a reference lends from the local it is of, a
//! value from what it is made of, and a call's result from the arguments
//! whose lifetimes the callee's signature has in its result.

use super::each_stmt;
use crate::cx::Cx;
use charon_lib::ast::llbc_ast as llbc;
use charon_lib::ast::{
    AstVisitable, FnOperand, FnPtr, FnPtrKind, FunDecl, Operand, OutlivesPred, Place, PlaceKind,
    ProjectionElem, RefKind, Region, Rvalue, TraitRefKind, Ty, TyKind, TypeDbVar,
};
use std::collections::{BTreeMap, BTreeSet};

/// The first of `kept`, locals that outlive the statements `of`, that may
/// borrow from one of `ending`, with that one.
pub(super) fn of_ending(
    cx: &Cx,
    of: &[&llbc::Statement],
    kept: impl Iterator<Item = usize>,
    ending: &BTreeSet<usize>,
) -> Option<(usize, usize)> {
    let mut lenders = Lenders {
        cx,
        of: BTreeMap::new(),
    };
    // A loop can pass a borrow from a later statement to an earlier one.
    loop {
        let before = lenders.count();
        for s in of {
            each_stmt(s, &mut |s| lenders.statement(s));
        }
        if lenders.count() == before {
            break;
        }
    }
    kept.into_iter().find_map(|l| {
        let from = lenders.of.get(&l)?;
        Some((l, *from.intersection(ending).next()?))
    })
}

/// The locals that each local of `body` may borrow from.
pub(super) fn lenders(cx: &Cx, body: &llbc::Block) -> BTreeMap<usize, BTreeSet<usize>> {
    let mut lenders = Lenders {
        cx,
        of: BTreeMap::new(),
    };
    loop {
        let before = lenders.count();
        super::each_in(body, &mut |s| lenders.statement(s));
        if lenders.count() == before {
            break;
        }
    }
    lenders.of
}

struct Lenders<'c, 'a> {
    cx: &'c Cx<'a>,
    /// The locals each local may borrow from.
    of: BTreeMap<usize, BTreeSet<usize>>,
}

/// Whether a value of type `t` can hold a borrow. A type parameter stands
/// for a type that may.
pub(super) fn may_borrow(t: &Ty) -> bool {
    let mut found = false;
    t.dyn_visit(|t: &Ty| {
        found |= matches!(
            t.kind(),
            TyKind::Ref(..)
                | TyKind::RawPtr(..)
                | TyKind::TypeVar(_)
                | TyKind::TraitType(..)
                | TyKind::DynTrait(_)
        );
    });
    t.dyn_visit(|r: &Region| found |= !matches!(r, Region::Static));
    found
}

/// The local `p` is in, and whether `p` is behind a reference or raw
/// pointer the local holds: what the local borrows from, and not the local.
fn root(p: &Place) -> Option<(usize, bool)> {
    let mut behind = false;
    let mut p = p;
    loop {
        match &p.kind {
            PlaceKind::Local(l) => return Some((l.index(), behind)),
            PlaceKind::Projection(proj) => {
                behind |= matches!(proj.1, ProjectionElem::Deref)
                    && matches!(proj.0.ty.kind(), TyKind::Ref(..) | TyKind::RawPtr(..));
                p = &proj.0;
            }
            PlaceKind::Global(_) => return None,
        }
    }
}

impl Lenders<'_, '_> {
    fn count(&self) -> usize {
        self.of.values().map(BTreeSet::len).sum()
    }

    fn held(&self, l: usize) -> BTreeSet<usize> {
        self.of.get(&l).cloned().unwrap_or_default()
    }

    /// What a reference to `p` borrows from.
    fn referent(&self, p: &Place) -> BTreeSet<usize> {
        match root(p) {
            Some((l, true)) => self.held(l),
            Some((l, false)) => BTreeSet::from([l]),
            None => BTreeSet::new(),
        }
    }

    /// What the value of `o` borrows from.
    fn operand(&self, o: &Operand) -> BTreeSet<usize> {
        match o {
            Operand::Copy(p, _) | Operand::Read(p) | Operand::Move(p) if may_borrow(&p.ty) => {
                root(p).map(|(l, _)| self.held(l)).unwrap_or_default()
            }
            _ => BTreeSet::new(),
        }
    }

    /// Gives `from` to what is written to `p`: its local, and through a
    /// reference what the local borrows from.
    fn lend(&mut self, p: &Place, from: &BTreeSet<usize>) {
        if from.is_empty() || !may_borrow(&p.ty) {
            return;
        }
        let Some((l, behind)) = root(p) else {
            return;
        };
        let mut to = BTreeSet::from([l]);
        if behind {
            to.extend(self.held(l));
        }
        for l in to {
            self.of.entry(l).or_default().extend(from);
        }
    }

    fn statement(&mut self, s: &llbc::Statement) {
        match &s.kind {
            llbc::StatementKind::Assign(dest, value) => {
                let from = match &**value {
                    Rvalue::Ref { place, .. } | Rvalue::RawPtr { place, .. } => {
                        self.referent(place)
                    }
                    _ => {
                        let mut from = BTreeSet::new();
                        value.dyn_visit(|o: &Operand| from.extend(self.operand(o)));
                        from
                    }
                };
                self.lend(dest, &from);
            }
            llbc::StatementKind::Call { call, dest, .. } => {
                let callee = match &call.func {
                    FnOperand::Regular(f) => self.callee(f),
                    FnOperand::Dynamic(..) => None,
                };
                let passes = Passes::of(callee);
                let mut from = BTreeSet::new();
                for (i, arg) in call.args.iter().enumerate() {
                    if passes.to_result(i) {
                        from.extend(self.operand(arg));
                    }
                }
                self.lend(dest, &from);
                // What a `&mut` argument refers to may keep what the others
                // lend, as a list that is pushed to does.
                let mut all = BTreeSet::new();
                for arg in &call.args {
                    all.extend(self.operand(arg));
                }
                for arg in &call.args {
                    let (Operand::Copy(p, _) | Operand::Read(p) | Operand::Move(p)) = arg else {
                        continue;
                    };
                    let TyKind::Ref(_, inner, RefKind::Mut) = p.ty.kind() else {
                        continue;
                    };
                    if !may_borrow(inner) {
                        continue;
                    }
                    for l in self.operand(arg) {
                        let others = all.iter().filter(|o| **o != l).copied();
                        self.of.entry(l).or_default().extend(others);
                    }
                }
            }
            _ => {}
        }
    }

    /// The declaration of the function a call runs, when the call names it.
    fn callee(&self, f: &FnPtr) -> Option<&FunDecl> {
        let k = self.cx.k;
        match &*f.kind {
            FnPtrKind::Fun(id) => k.fun_decls.get(*id),
            FnPtrKind::Trait(tref, method) => {
                let TraitRefKind::TraitImpl(imp) = &tref.kind else {
                    return None;
                };
                let m = k.trait_impls.get(imp.id)?.methods.get(*method)?;
                k.fun_decls.get(m.skip_binder.id)
            }
        }
    }
}

/// Which arguments of a call its result may borrow from.
enum Passes<'d> {
    /// Any: nothing tells.
    All,
    /// Those whose types have a lifetime or a type parameter that the
    /// result's type has.
    Sharing(&'d FunDecl, Shared),
}

/// The lifetimes a type names, but `'static`, and its type parameters.
#[derive(Default)]
struct Shared {
    regions: Vec<Region>,
    params: Vec<TypeDbVar>,
    /// Whether it has a type that only a use of the function tells.
    open: bool,
}

impl Shared {
    fn of(t: &Ty) -> Self {
        let mut out = Shared::default();
        t.dyn_visit(|r: &Region| match r {
            Region::Static => {}
            Region::Var(_) => out.regions.push(r.clone()),
            _ => out.open = true,
        });
        t.dyn_visit(|t: &Ty| match t.kind() {
            TyKind::TypeVar(v) => out.params.push(*v),
            TyKind::TraitType(..) | TyKind::DynTrait(_) => out.open = true,
            _ => {}
        });
        out
    }

    fn meets(&self, other: &Shared) -> bool {
        self.regions.iter().any(|r| other.regions.contains(r))
            || self.params.iter().any(|p| other.params.contains(p))
    }
}

impl<'d> Passes<'d> {
    fn of(callee: Option<&'d FunDecl>) -> Self {
        let Some(d) = callee else {
            return Passes::All;
        };
        let result = Shared::of(&d.signature.output);
        // What outlives a lifetime can stand in for it.
        let outlives = d.generics.outlives.iter();
        let stands_in = |p: &OutlivesPred| !matches!(p.1, Region::Static);
        if result.open || outlives.map(|p| &p.skip_binder).any(stands_in) {
            Passes::All
        } else {
            Passes::Sharing(d, result)
        }
    }

    fn to_result(&self, arg: usize) -> bool {
        match self {
            Passes::All => true,
            Passes::Sharing(d, result) => d.signature.inputs.get(arg).is_none_or(|input| {
                let input = Shared::of(input);
                input.open || input.meets(result)
            }),
        }
    }
}
