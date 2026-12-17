//! Parts of lists, `&mut xs[a..b]`, that outlive one call. BAML has no views
//! of lists, so a part is a list of its own, with the list it is of and
//! where it starts kept next to it: every write through the part stores its
//! items back there. While it is in use, Rust lets nothing else touch the
//! list it is of.
//!
//! A local can be one where each value it gets is a part made there, another
//! such local, one side of a `split_at_mut`, or the result of a function of
//! the crate's own that gives one, and where each use of it reads, writes, or lends it to a call that
//! keeps nothing of it.

use crate::cx::{Adt, Cx};
use crate::ir::{Block, Expr, Op, Origin, Stmt};
use crate::lower::{Lower, range_start, small};
use crate::std_table::Mapped;
use charon_lib::ast::llbc_ast::{ExprBody, Statement, StatementKind};
use charon_lib::ast::{
    Body, BodyVisitable, BorrowKind, Call, FnOperand, FunDeclId, FunSource, IntTy, IntegerTy,
    LocalId, Operand, Place, PlaceKind, ProjectionElem, RefKind, Rvalue, ScalarTy, Ty, TyKind,
    TypeDeclRef,
};
use std::collections::{BTreeMap, BTreeSet};

/// Whether `t` is a `&mut [T]`.
pub(crate) fn is_slice_mut(t: &Ty) -> bool {
    matches!(t.kind(), TyKind::Ref(_, inner, RefKind::Mut)
        if matches!(inner.kind(), TyKind::Slice(..)))
}

fn slice_mut_local(p: &Place) -> Option<LocalId> {
    p.as_local().filter(|_| is_slice_mut(&p.ty))
}

/// The local of `*l` or `l`, a `&mut [T]`.
fn lent(p: &Place) -> Option<LocalId> {
    match &p.kind {
        PlaceKind::Projection(b) if b.1 == ProjectionElem::Deref => slice_mut_local(&b.0),
        _ => slice_mut_local(p),
    }
}

fn root(p: &Place) -> &Place {
    match &p.kind {
        PlaceKind::Projection(b) => root(&b.0),
        _ => p,
    }
}

/// The item of a `&mut [T]` local that `p` is, or is in.
fn item_of(p: &Place) -> Option<(&Place, LocalId)> {
    let PlaceKind::Projection(b) = &p.kind else {
        return None;
    };
    match (&b.1, lent(&b.0)) {
        (ProjectionElem::Index { .. }, Some(l)) => Some((p, l)),
        _ => item_of(&b.0),
    }
}

/// Whether `t` only refers to items that BAML shares, so that a write through
/// it reaches the item itself.
fn refers_to_shared(cx: &Cx, t: &Ty) -> bool {
    let args = |r: &TypeDeclRef, test: &dyn Fn(&Ty) -> bool| r.generics.types.iter().all(test);
    match t.kind() {
        TyKind::Ref(_, inner, RefKind::Mut) => !cx.is_copied(inner),
        TyKind::Adt(r) => match cx.adt(r) {
            Adt::Option => args(r, &|t| refers_to_shared(cx, t)),
            Adt::Foreign(key) if key == "core::slice::iter::IterMut" => {
                args(r, &|t| !cx.is_copied(t))
            }
            _ => false,
        },
        _ => false,
    }
}

/// How a call gives the `&mut [T]` it returns.
#[derive(Clone, Copy, PartialEq)]
enum Given {
    Part,
    /// A part of the first argument, by a range.
    PartOfFirst,
    /// It is the first argument.
    First,
    Other,
}

fn given(cx: &Cx, call: &Call) -> Given {
    let FnOperand::Regular(f) = &call.func else {
        return Given::Other;
    };
    match cx.local_callee(f) {
        Some(id) if cx.gives_part(id) => Given::Part,
        Some(id) if gives_first(cx, id) => Given::First,
        Some(_) => Given::Other,
        None if crate::names::std_key(cx, f).ends_with("::index_mut") => Given::PartOfFirst,
        None => Given::Other,
    }
}

/// Whether the function `id` returns its first parameter, a `&mut [T]`.
fn gives_first(cx: &Cx, id: FunDeclId) -> bool {
    let d = &cx.k.fun_decls[id];
    let Body::Structured(body) = &d.body else {
        return false;
    };
    let first = |t: &Ty| is_slice_mut(t) || matches!(t.kind(), TyKind::Ref(_, _, RefKind::Mut));
    if !d.signature.inputs.first().is_some_and(first) || !is_slice_mut(&d.signature.output) {
        return false;
    }
    let mut from: BTreeMap<LocalId, Vec<Option<LocalId>>> = BTreeMap::new();
    let mut only_moves = true;
    body.body.dyn_visit_in_body(|s: &Statement| match &s.kind {
        StatementKind::Assign(dest, value) => {
            let source = match &**value {
                Rvalue::Ref { place, .. } => match &place.kind {
                    PlaceKind::Projection(b) if b.1 == ProjectionElem::Deref => b.0.as_local(),
                    _ => None,
                },
                Rvalue::Use(Operand::Move(p) | Operand::Copy(p, _), _) => p.as_local(),
                _ => None,
            };
            match dest.as_local() {
                Some(l) => from.entry(l).or_default().push(source),
                None => only_moves = false,
            }
        }
        StatementKind::Call { .. } | StatementKind::Switch { .. } | StatementKind::Loop(_) => {
            only_moves = false;
        }
        _ => {}
    });
    let mut at = LocalId::new(0);
    for _ in 0..=from.len() {
        if at.index() == 1 {
            return only_moves;
        }
        match from.get(&at).map(Vec::as_slice) {
            Some([Some(l)]) => at = *l,
            _ => return false,
        }
    }
    false
}

#[derive(Default)]
struct Flow {
    /// The locals that share their list.
    same: Vec<(LocalId, LocalId)>,
    parts: BTreeSet<LocalId>,
    /// The parameters, each a whole list as the function starts.
    params: BTreeSet<LocalId>,
    /// Each part of a local, after that local.
    within: Vec<(LocalId, LocalId)>,
    /// Those that get or give a list in another way.
    other: BTreeSet<LocalId>,
    /// How many times each is lent to a call, read or written to.
    used: BTreeMap<LocalId, usize>,
    from_fns: BTreeSet<LocalId>,
    /// The pairs `split_at_mut` gives, and the list each is of.
    splits: BTreeMap<LocalId, Option<LocalId>>,
    /// The sides moved out of those pairs.
    sides: BTreeSet<LocalId>,
    /// The locals through which an item may be replaced by another, where
    /// other writes only change an item.
    replaced: BTreeSet<LocalId>,
}

/// Whether the std function `key`, given a `&mut [T]`, replaces no item by
/// itself.
fn keeps_items(key: &str) -> bool {
    matches!(
        key,
        "[T]::iter_mut" | "[T]::iter" | "[T]::len" | "[T]::is_empty" | "[T]::split_at_mut"
    )
}

fn is_split(cx: &Cx, call: &Call) -> bool {
    matches!(&call.func, FnOperand::Regular(f)
        if cx.local_callee(f).is_none() && crate::names::std_key(cx, f) == "[T]::split_at_mut")
}

/// The pair `p` is a side of, and which.
fn side(p: &Place) -> Option<(LocalId, usize)> {
    match &p.kind {
        PlaceKind::Projection(b) if is_slice_mut(&p.ty) => match &b.1 {
            ProjectionElem::Field(_, i) => Some((b.0.as_local()?, i.index())),
            _ => None,
        },
        _ => None,
    }
}

impl Flow {
    fn of(cx: &Cx, body: &ExprBody) -> Flow {
        let mut flow = Flow::default();
        for l in body
            .locals
            .locals
            .iter()
            .skip(1)
            .take(body.locals.arg_count)
        {
            flow.params.insert(l.index);
        }
        body.body
            .dyn_visit_in_body(|s: &Statement| flow.statement(cx, s));
        body.body.dyn_visit_in_body(|p: &Place| {
            if let PlaceKind::Projection(b) = &p.kind
                && b.1 != ProjectionElem::Deref
                && let Some(l) = lent(&b.0)
            {
                *flow.used.entry(l).or_default() += 1;
            }
        });
        flow
    }

    fn pass(&mut self, from: LocalId, dest: &Place) {
        match slice_mut_local(dest) {
            Some(to) => self.same.push((from, to)),
            None => {
                self.other.insert(from);
            }
        }
    }

    /// Notes the parts whose items `s` may replace.
    fn replacing(&mut self, cx: &Cx, s: &Statement) {
        let dest = match &s.kind {
            StatementKind::Assign(dest, value) => {
                if let Rvalue::Aggregate(_, args) = &**value {
                    let moved = args.iter().filter_map(|a| match a {
                        Operand::Move(p) | Operand::Copy(p, _) => slice_mut_local(p),
                        _ => None,
                    });
                    self.replaced.extend(moved);
                }
                dest
            }
            StatementKind::Call { call, dest, .. } => {
                let keeps = matches!(&call.func, FnOperand::Regular(f)
                    if cx.local_callee(f).is_none()
                        && keeps_items(&crate::names::std_key(cx, f)));
                if !keeps {
                    let lent = call.args.iter().filter_map(|a| match a {
                        Operand::Move(p) | Operand::Copy(p, _) => slice_mut_local(p),
                        _ => None,
                    });
                    self.replaced.extend(lent);
                }
                dest
            }
            _ => return,
        };
        if let Some((item, l)) = item_of(dest)
            && std::ptr::eq(item, dest)
        {
            self.replaced.insert(l);
        }
    }

    /// The sides of a `split_at_mut` that can be lists of their own because
    /// BAML shares their items and none is replaced.
    fn shared_sides(&self, cx: &Cx, body: &ExprBody) -> BTreeSet<usize> {
        let shares = |l: LocalId| match body.locals[l].ty.kind() {
            TyKind::Ref(_, list, _) => match list.kind() {
                TyKind::Slice(item, _) => !cx.is_copied(item),
                _ => false,
            },
            _ => false,
        };
        let only_changed = |l: LocalId| {
            let mut reached = BTreeSet::from([l]);
            let mut left = vec![l];
            while let Some(l) = left.pop() {
                let same = self.same.iter().flat_map(|(a, b)| [(*a, *b), (*b, *a)]);
                for (from, to) in same.chain(self.within.iter().copied()) {
                    if from == l && reached.insert(to) {
                        left.push(to);
                    }
                }
            }
            !reached.contains(&LocalId::new(0)) && reached.is_disjoint(&self.replaced)
        };
        let sides = self.sides.iter().copied();
        sides
            .filter(|l| shares(*l) && only_changed(*l))
            .map(LocalId::index)
            .collect()
    }

    fn statement(&mut self, cx: &Cx, s: &Statement) {
        self.replacing(cx, s);
        match &s.kind {
            StatementKind::Assign(dest, value) => {
                let before = self.same.len();
                match &**value {
                    Rvalue::Ref {
                        place,
                        kind: BorrowKind::Shared,
                        ..
                    } => {
                        if let Some(l) = lent(place) {
                            *self.used.entry(l).or_default() += 1;
                        }
                    }
                    Rvalue::Ref { place, .. } => match lent(place) {
                        Some(l) => self.pass(l, dest),
                        None if item_of(place).is_some() && refers_to_shared(cx, &dest.ty) => {}
                        None => {
                            if let Some(l) = slice_mut_local(root(place)) {
                                self.other.insert(l);
                            }
                        }
                    },
                    Rvalue::Use(Operand::Move(p) | Operand::Copy(p, _) | Operand::Read(p), _)
                        if slice_mut_local(p).is_some() =>
                    {
                        self.pass(p.as_local().expect("a local"), dest);
                    }
                    Rvalue::Use(Operand::Move(p) | Operand::Copy(p, _) | Operand::Read(p), _)
                        if let Some(of) =
                            side(p).and_then(|(pair, _)| self.splits.get(&pair).copied())
                            && let Some(to) = slice_mut_local(dest) =>
                    {
                        self.parts.insert(to);
                        self.sides.insert(to);
                        self.from_fns.insert(to);
                        self.within.extend(of.map(|of| (of, to)));
                        return;
                    }
                    value => value.dyn_visit_in_body(|o: &Operand| {
                        if let Operand::Move(p) | Operand::Copy(p, _) = o
                            && let Some(l) = slice_mut_local(p)
                        {
                            self.other.insert(l);
                        }
                    }),
                }
                if let Some(to) = slice_mut_local(dest)
                    && self.same.len() == before
                {
                    self.other.insert(to);
                }
            }
            StatementKind::Call { call, dest, .. }
                if let Some(pair) = dest.as_local()
                    && is_split(cx, call) =>
            {
                let of = match &call.args[0] {
                    Operand::Move(p) | Operand::Copy(p, _) | Operand::Read(p) => lent(p),
                    Operand::Const(_) => None,
                };
                self.splits.insert(pair, of);
            }
            StatementKind::Call { call, dest, .. } => {
                let how = slice_mut_local(dest).map(|to| (to, given(cx, call)));
                for (i, a) in call.args.iter().enumerate() {
                    let (Operand::Move(p) | Operand::Copy(p, _) | Operand::Read(p)) = a else {
                        continue;
                    };
                    let Some(l) = slice_mut_local(p) else {
                        continue;
                    };
                    match &how {
                        Some((to, Given::First)) if i == 0 => self.same.push((l, *to)),
                        Some((to, Given::PartOfFirst)) if i == 0 => self.within.push((l, *to)),
                        _ if crate::boundary::borrows(&dest.ty)
                            && !refers_to_shared(cx, &dest.ty) =>
                        {
                            self.other.insert(l);
                        }
                        _ => *self.used.entry(l).or_default() += 1,
                    }
                }
                match how {
                    Some((to, Given::Part | Given::PartOfFirst)) => {
                        self.parts.insert(to);
                        if matches!(&call.func, FnOperand::Regular(f)
                            if cx.local_callee(f).is_some())
                        {
                            self.from_fns.insert(to);
                        }
                    }
                    Some((to, Given::Other)) => {
                        self.other.insert(to);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// The locals that are parts, where `returned` says that the result may
    /// be one. A part used once needs no local.
    fn locals(&self, returned: bool) -> BTreeSet<usize> {
        let mut left: BTreeSet<LocalId> = self.parts.clone();
        let mut groups = vec![];
        while let Some(l) = left.pop_first() {
            let mut group = BTreeSet::from([l]);
            loop {
                let before = group.len();
                for (a, b) in &self.same {
                    if group.contains(a) || group.contains(b) {
                        group.extend([*a, *b]);
                    }
                }
                if group.len() == before {
                    break;
                }
            }
            left.retain(|l| !group.contains(l));
            let result = LocalId::new(0);
            let uses: usize = group.iter().filter_map(|l| self.used.get(l)).sum();
            let kept = uses > 1
                || group.contains(&result)
                || !self.from_fns.is_disjoint(&group)
                || !self.params.is_disjoint(&group);
            let can = group.is_disjoint(&self.other) && (returned || !group.contains(&result));
            groups.push((group, kept, can));
        }
        // What a part of a part stores goes to the list both are of, so each
        // needs the other to have one.
        loop {
            let find = |l: &LocalId| groups.iter().position(|(g, ..)| g.contains(l));
            let linked: Vec<(usize, usize)> = self
                .within
                .iter()
                .filter_map(|(of, part)| Some((find(of)?, find(part)?)))
                .collect();
            let mut changed = false;
            for (a, b) in linked {
                let (kept, can) = (groups[a].1 || groups[b].1, groups[a].2 && groups[b].2);
                for i in [a, b] {
                    changed |= (groups[i].1, groups[i].2) != (kept, can);
                    (groups[i].1, groups[i].2) = (kept, can);
                }
            }
            if !changed {
                break;
            }
        }
        groups
            .into_iter()
            .filter(|(_, kept, can)| *kept && *can)
            .flat_map(|(group, ..)| group)
            .map(LocalId::index)
            .collect()
    }
}

impl Cx<'_> {
    /// Whether the port of `id` returns, after the part of a list it gives,
    /// that list and where the part starts.
    pub(crate) fn gives_part(&self, id: FunDeclId) -> bool {
        if let Some(known) = self.part_givers.borrow().get(&id) {
            return *known;
        }
        // A function that calls itself gives none.
        self.part_givers.borrow_mut().insert(id, false);
        let d = &self.k.fun_decls[id];
        let gives = is_slice_mut(&d.signature.output)
            && !matches!(
                d.src,
                FunSource::TraitImpl { .. } | FunSource::TraitDefault { .. }
            )
            && self.in_out(id).is_empty()
            && matches!(&d.body, Body::Structured(body)
                if Flow::of(self, body).locals(true).contains(&0));
        self.part_givers.borrow_mut().insert(id, gives);
        gives
    }
}

/// The locals of `body` that are parts, for the function `id` or a body that
/// is no function of its own, and the sides of a `split_at_mut` that need not
/// be.
pub(crate) fn parts(
    cx: &Cx,
    body: &ExprBody,
    id: Option<FunDeclId>,
) -> (BTreeSet<usize>, BTreeSet<usize>) {
    let flow = Flow::of(cx, body);
    let kept = flow.locals(id.is_some_and(|id| cx.gives_part(id)));
    (kept, flow.shared_sides(cx, body))
}

impl Lower<'_, '_> {
    fn is_part(&self, p: &Place) -> Option<[usize; 3]> {
        let l = slice_mut_local(p)?.index();
        let [of, at] = self.companions.get(&l)?[..] else {
            return None;
        };
        Some([l, of, at])
    }

    fn named(&self, l: usize) -> Expr {
        self.aliases.get(&l).cloned().unwrap_or(Expr::Local(l))
    }

    /// `to = from`, where both are parts.
    fn same_part(&mut self, [to, of, at]: [usize; 3], from: &Place, out: &mut Block) -> bool {
        let Some([l, from_of, from_at]) = lent(from).and_then(|l| {
            let c = self.companions.get(&l.index())?;
            Some([l.index(), *c.first()?, *c.get(1)?])
        }) else {
            return false;
        };
        let l = self.named(l);
        if self.single_def_temp(to) {
            self.aliases.insert(to, l);
            self.companions.insert(to, vec![from_of, from_at]);
            return true;
        }
        out.extend([
            Stmt::Set(to, l),
            Stmt::Set(of, Expr::Local(from_of)),
            Stmt::Set(at, Expr::Local(from_at)),
        ]);
        true
    }

    /// Lowers `dest = value` where `dest` is a part.
    pub(crate) fn part_moved(&mut self, dest: &Place, value: &Rvalue, out: &mut Block) -> bool {
        if self.side_taken(dest, value, out) {
            return true;
        }
        let Some(part) = self.is_part(dest) else {
            return false;
        };
        match value {
            Rvalue::Ref { place: p, .. }
            | Rvalue::Use(Operand::Move(p) | Operand::Copy(p, _) | Operand::Read(p), _) => {
                self.same_part(part, p, out)
            }
            _ => false,
        }
    }

    /// Lowers a `split_at_mut`: the sides are made where they are moved out
    /// of the pair.
    pub(crate) fn split_made(&mut self, call: &Call, dest: &Place, out: &mut Block) -> bool {
        let (Some(pair), true) = (dest.as_local(), is_split(self.cx, call)) else {
            return false;
        };
        let args: Vec<Expr> = call.args.iter().map(|a| self.operand(a)).collect();
        let [list, at] = <[Expr; 2]>::try_from(args).expect("a list and an index");
        let from = match &call.args[0] {
            Operand::Move(p) | Operand::Copy(p, _) | Operand::Read(p) => lent(p),
            Operand::Const(_) => None,
        };
        let from = from.and_then(|l| self.companions.get(&l.index()).cloned());
        let outer = match from.as_deref() {
            Some([of, at]) => Some((Expr::Local(*of), Expr::Local(*at))),
            _ if matches!(list, Expr::Op(Op::SliceMut, _)) => None,
            _ => Some((list.clone(), Expr::int(0))),
        };
        let small_int = TyKind::Scalar(ScalarTy::Integer(IntegerTy::Signed(IntTy::I32)));
        let mid = self.fresh(Some("mid".into()), small_int.into_ty(), Origin::Temp);
        out.push(Stmt::Set(mid, small(at)));
        let item = crate::cx::element(self.ty(&call.args[0].ty().clone()));
        let sides = vec![list, Expr::Local(mid)];
        let sides = crate::std_table::rstd(self, "list_split_at", vec![item], sides);
        out.push(Stmt::Set(pair.index(), sides));
        self.splits.insert(pair.index(), (outer, mid));
        true
    }

    /// Lowers `dest = pair.0`, where a `split_at_mut` gave the pair.
    fn side_taken(&mut self, dest: &Place, value: &Rvalue, out: &mut Block) -> bool {
        let Rvalue::Use(Operand::Move(p) | Operand::Copy(p, _) | Operand::Read(p), _) = value
        else {
            return false;
        };
        let Some((pair, side)) = side(p) else {
            return false;
        };
        let Some((outer, mid)) = self.splits.get(&pair.index()).cloned() else {
            return false;
        };
        let part = self.is_part(dest);
        if part.is_none()
            && let Some(to) = dest.as_local()
            && self.shared_sides.contains(&to.index())
        {
            let value = self.place(p);
            out.push(Stmt::Set(to.index(), value));
            return true;
        }
        let (Some([to, of, at]), Some((list, start))) = (part, outer) else {
            out.push(Stmt::Expr(self.cx.hole("a kept side of `split_at_mut`")));
            return true;
        };
        let start = match (side, start) {
            (0, start) => start,
            (_, Expr::Lit(_)) => Expr::Local(mid),
            (_, start) => Expr::bin("+", start, Expr::Local(mid)),
        };
        let value = self.place(p);
        out.extend([
            Stmt::Set(at, start),
            Stmt::Set(of, list),
            Stmt::Set(to, value),
        ]);
        true
    }

    /// Lowers a call that gives the part `dest`.
    pub(crate) fn part_made(&mut self, call: &Call, dest: &Place, out: &mut Block) -> bool {
        let Some([to, of, at]) = self.is_part(dest) else {
            return false;
        };
        let (from, start) = match self.call(call, dest) {
            Mapped::Alias(Expr::Op(Op::SliceMut, args)) => {
                let [list, range, _] = args.as_slice() else {
                    unreachable!("a part is of a list, by a range, or a hole");
                };
                let start = small(range_start(range));
                let outer = match call.args.first() {
                    Some(Operand::Move(p) | Operand::Copy(p, _)) => lent(p),
                    _ => None,
                };
                let outer = outer.and_then(|l| self.companions.get(&l.index()).cloned());
                let (list, start) = match outer.as_deref() {
                    Some([list, at]) => {
                        let start = Expr::bin("+", Expr::Local(*at), start);
                        (Expr::Local(*list), start)
                    }
                    _ => (list.clone(), start),
                };
                out.push(Stmt::Set(of, list));
                (Expr::Op(Op::IndexOf, args[..2].to_vec()), start)
            }
            Mapped::StmtsThen(stmts, e) => {
                out.extend(stmts);
                out.push(Stmt::Set(to, e));
                return true;
            }
            Mapped::Alias(e) | Mapped::Expr(e) => {
                // A function that returns its argument gives the same list.
                if let Some(Operand::Move(p) | Operand::Copy(p, _)) = call.args.first()
                    && lent(p).is_some_and(|l| self.companions.contains_key(&l.index()))
                {
                    let from = lent(p).expect("a part").index();
                    let next = self.companions[&from].clone();
                    out.push(Stmt::Set(to, e));
                    out.push(Stmt::Set(of, Expr::Local(next[0])));
                    out.push(Stmt::Set(at, Expr::Local(next[1])));
                    return true;
                }
                out.push(Stmt::Set(of, e));
                (Expr::Local(of), Expr::int(0))
            }
            _ => return false,
        };
        out.push(Stmt::Set(at, start));
        out.push(Stmt::Set(to, from));
        true
    }

    /// What stores the part `l` back into its list, when it is one.
    pub(crate) fn part_stored(&mut self, l: usize) -> Option<Stmt> {
        let [of, at] = self.companions.get(&l)?[..] else {
            return None;
        };
        let args = vec![Expr::Local(of), Expr::Local(at), self.named(l)];
        let store = crate::std_table::rstd(self, "fill_part", vec![], args);
        Some(Stmt::Expr(store))
    }

    /// Stores back what a write to `p` changed of the part it goes through.
    pub(crate) fn part_written(&mut self, p: &Place, out: &mut Block) {
        if let Some((item, l)) = item_of(p)
            && let Some([of, at]) = self.companions.get(&l.index()).map(Vec::as_slice)
        {
            let (of, at) = (*of, *at);
            if let Expr::Index(part, i) = self.place(item) {
                let held = Expr::Index(
                    Box::new(Expr::Local(of)),
                    Box::new(Expr::bin("+", Expr::Local(at), *i.clone())),
                );
                out.push(Stmt::Assign(held, Expr::Index(part, i)));
                return;
            }
        }
        let l = match &p.kind {
            PlaceKind::Projection(..) => root(p).as_local(),
            _ => None,
        };
        out.extend(l.and_then(|l| self.part_stored(l.index())));
    }

    /// Stores back the parts a call took as `&mut`.
    pub(crate) fn parts_lent(&mut self, args: &[Operand], out: &mut Block) {
        for a in args {
            if let Operand::Move(p) | Operand::Copy(p, _) | Operand::Read(p) = a
                && let Some(l) = slice_mut_local(p)
            {
                out.extend(self.part_stored(l.index()));
            }
        }
    }
}
