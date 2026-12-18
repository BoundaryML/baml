//! Writes through `&mut`. BAML passes classes, lists and maps by reference
//! and everything else by value, so a `&mut` to a number, a string or an
//! `Option` is only a copy of it. A function that writes through such a
//! parameter returns the new value after its result, and its callers store
//! it; any other write through such a reference is a hole.

use crate::cx::{Adt, Cx, Foreign, foreign_ty};
use crate::ir::{self, Block, Expr, Origin, Stmt};
use crate::lower::Lower;
use crate::std_table::found_at;
use crate::visit::VisitOnce;
use baml_codegen::Ty as B;
use charon_lib::ast::llbc_ast::{ExprBody, Statement, StatementKind};
use charon_lib::ast::{
    Body, BodyVisitable, BorrowKind, FieldId, FnOperand, FunDeclId, FunSig, FunSource, LocalId,
    Operand, Place, PlaceKind, ProjectionElem, RefKind, Rvalue, Ty, TyKind, TypeDeclKind,
    TypeDeclRef, TypeVarId,
};
use std::collections::BTreeSet;

/// What BAML holds for the target of a `&mut`.
pub(crate) enum Pointee {
    /// A value: the reference is a copy of it.
    Copied,
    List,
    Struct(TypeDeclRef),
    /// A map, a handle, or a type not known here. It is shared, or may be,
    /// but can't be replaced as a whole.
    Opaque,
}

impl Cx<'_> {
    pub(crate) fn pointee(&self, t: &Ty) -> Pointee {
        match t.kind() {
            TyKind::Array(..) | TyKind::Slice(..) => Pointee::List,
            TyKind::TypeVar(_) | TyKind::TraitType(..) | TyKind::DynTrait(_) => Pointee::Opaque,
            TyKind::Adt(r) if self.rust_type_ref(r).is_some() => Pointee::Opaque,
            TyKind::Adt(r) => {
                let arg = |i: usize| self.pointee(&r.generics.types[TypeVarId::new(i)]);
                match self.adt(r) {
                    Adt::Box => arg(0),
                    Adt::Vec | Adt::RangeFrom => Pointee::List,
                    Adt::Cell | Adt::Range | Adt::RangeTo | Adt::StdEnum(_) => Pointee::Opaque,
                    Adt::Struct(_) => Pointee::Struct(r.clone()),
                    Adt::Foreign(key) => match foreign_ty(&key) {
                        Some(Foreign::Is(_)) => Pointee::Copied,
                        Some(Foreign::Arg(i)) => arg(i),
                        Some(
                            Foreign::ListOf(_)
                            | Foreign::ListsOf(_)
                            | Foreign::Enumerate
                            | Foreign::Entries
                            | Foreign::Zip,
                        ) => Pointee::List,
                        _ => Pointee::Opaque,
                    },
                    _ => Pointee::Copied,
                }
            }
            _ => Pointee::Copied,
        }
    }

    pub(crate) fn is_copied(&self, t: &Ty) -> bool {
        matches!(self.pointee(t), Pointee::Copied)
    }

    /// The target of a `&mut` BAML only holds a copy of.
    pub(crate) fn copied_target<'t>(&self, t: &'t Ty) -> Option<&'t Ty> {
        match t.kind() {
            TyKind::Ref(_, inner, RefKind::Mut) if self.is_copied(inner) => Some(inner),
            _ => None,
        }
    }

    /// The parameters of `id` whose new values its BAML port returns: each
    /// `&mut` to a value that its body may write.
    pub(crate) fn in_out(&self, id: FunDeclId) -> Vec<usize> {
        if let Some(found) = self.in_out.borrow().get(&id) {
            return found.clone();
        }
        let Some(d) = self.k.fun_decls.get(id) else {
            return vec![];
        };
        let Body::Structured(body) = &d.body else {
            return vec![];
        };
        let mut found: Vec<usize> = (0..d.signature.inputs.len())
            .filter(|i| self.copied_target(&d.signature.inputs[*i]).is_some())
            .collect();
        // One that calls itself is taken to write them all.
        self.in_out.borrow_mut().insert(id, found.clone());
        let hands_on = self.outlined.borrow().contains_key(&id);
        let declared = self.method_in_out(id);
        found.retain(|i| {
            let p = LocalId::new(i + 1);
            declared.contains(i) || self.writes_through(body, p, hands_on, &mut BTreeSet::new())
        });
        self.in_out.borrow_mut().insert(id, found.clone());
        found
    }

    /// The parameters whose new values each implementation of a method with
    /// this signature in a local trait returns, whether it writes them or not.
    pub(crate) fn declared_in_out(&self, sig: &FunSig) -> Vec<usize> {
        (0..sig.inputs.len())
            .filter(|i| self.copied_target(&sig.inputs[*i]).is_some())
            .collect()
    }

    /// [`Cx::declared_in_out`] of the trait method that `id` implements.
    pub(crate) fn method_in_out(&self, id: FunDeclId) -> Vec<usize> {
        let (FunSource::TraitImpl {
            trait_ref,
            item_id: method,
            ..
        }
        | FunSource::TraitDefault {
            trait_ref,
            item_id: method,
            ..
        }) = &self.k.fun_decls[id].src
        else {
            return vec![];
        };
        if !self.is_local_trait(trait_ref.id) {
            return vec![];
        }
        let method = self.k.trait_decls[trait_ref.id].methods.get(*method);
        method.map_or(vec![], |m| self.declared_in_out(&m.skip_binder.signature))
    }

    /// Whether `body` writes the target of the reference `p`, or hands the
    /// reference to what may: any call, when `hands_on`.
    fn writes_through(
        &self,
        body: &ExprBody,
        p: LocalId,
        hands_on: bool,
        seen: &mut BTreeSet<LocalId>,
    ) -> bool {
        let is_param = seen.is_empty();
        if !seen.insert(p) {
            return false;
        }
        // Another local that holds the reference is set to do so.
        let writes = |dest: &Place| self.is_whole(dest, p) && (is_param || !dest.is_local());
        let is_p = |o: &Operand| {
            matches!(o, Operand::Move(place) | Operand::Copy(place, _)
                if place.as_local() == Some(p))
        };
        let uses = |v: &Rvalue| {
            let mut found = false;
            v.dyn_visit_in_body(|o: &Operand| found |= is_p(o));
            found
        };
        let mut found = false;
        // The locals that hold the same reference.
        let mut same = BTreeSet::new();
        body.body.dyn_visit_in_body(|s: &Statement| {
            found |= match &s.kind {
                StatementKind::Assign(dest, value) => {
                    let copied = match &**value {
                        Rvalue::Ref { place, kind, .. }
                            if *kind != BorrowKind::Shared && self.is_whole(place, p) =>
                        {
                            Some(is_target(place, p))
                        }
                        Rvalue::Use(o, ..) if is_p(o) => Some(true),
                        v => uses(v).then_some(false),
                    };
                    let returned = LocalId::new(0);
                    writes(dest)
                        || match (copied, dest.as_local()) {
                            (None, _) => false,
                            (Some(true), Some(q)) if q != returned => {
                                same.insert(q);
                                false
                            }
                            _ => true,
                        }
                }
                StatementKind::Call { dest, call, .. } => {
                    let mut args = call.args.iter().enumerate();
                    writes(dest)
                        || args.any(|(i, a)| {
                            is_p(a) && (hands_on || self.may_write(&call.func, i, &dest.ty))
                        })
                }
                _ => false,
            }
        });
        found
            || same
                .into_iter()
                .any(|q| self.writes_through(body, q, hands_on, seen))
    }

    /// Whether the callee `f` may write the target of the reference that is
    /// its `i`th argument, or give the reference back.
    fn may_write(&self, f: &FnOperand, i: usize, result: &Ty) -> bool {
        let FnOperand::Regular(f) = f else {
            return true;
        };
        let mut lends = false;
        result.visit_once(|t: &Ty| lends |= matches!(t.kind(), TyKind::Ref(_, _, RefKind::Mut)));
        // What stays in Rust gives a new object for each.
        if lends || self.rust_call_ref(f).is_some() {
            return true;
        }
        self.local_callee(f).is_none_or(|id| {
            let has_body = matches!(self.k.fun_decls[id].body, Body::Structured(_));
            !has_body || self.in_out(id).contains(&i)
        })
    }

    /// Whether writing `place` changes the value `p` refers to, and not an
    /// object reached through it.
    fn is_whole(&self, place: &Place, p: LocalId) -> bool {
        match &place.kind {
            PlaceKind::Local(l) => *l == p,
            PlaceKind::Global(_) => false,
            PlaceKind::Projection(b) => {
                let (base, elem) = &**b;
                let in_object = match elem {
                    // Through a reference BAML shares, the object behind it.
                    ProjectionElem::Deref => {
                        matches!(base.kind, PlaceKind::Projection(_))
                            && matches!(base.ty.kind(), TyKind::Ref(_, t, _) if !self.is_copied(t))
                    }
                    ProjectionElem::Field(variant, _) => match base.ty.kind() {
                        TyKind::Adt(r) => match self.adt(r) {
                            Adt::Struct(_) => true,
                            Adt::Option | Adt::Scalar => false,
                            _ => variant.is_some(),
                        },
                        _ => true,
                    },
                    _ => true,
                };
                !in_object && self.is_whole(base, p)
            }
        }
    }
}

/// Whether `place` is the target of the reference `p`, and no part of it.
fn is_target(place: &Place, p: LocalId) -> bool {
    matches!(place.as_projection(), Some((base, ProjectionElem::Deref)) if base.as_local() == Some(p))
}

/// Whether `p` reads a capture of the closure whose body this is.
pub(crate) fn is_capture(cx: &Cx, p: &Place) -> bool {
    match p.as_projection() {
        Some((base, ProjectionElem::Deref)) => is_capture(cx, base),
        Some((base, ProjectionElem::Field(None, _))) => {
            matches!(base.ty.kind(), TyKind::Adt(r) if cx.adt(r) == Adt::Closure)
        }
        _ => false,
    }
}

/// Whether `e` is a panic.
fn diverges(e: &Expr) -> bool {
    matches!(e, Expr::Call(f, _) if f.iter().eq(["baml", "sys", "panic"]))
}

impl Lower<'_, '_> {
    /// The target of the reference the place `p` holds, when writing `p`
    /// changes only BAML's copy of the reference.
    pub(crate) fn through(&self, p: &Expr) -> Option<Ty> {
        if let Expr::Local(l) = p {
            if self.in_out.contains(l) {
                return None;
            }
            if let TyKind::Ref(_, inner, RefKind::Mut) | TyKind::RawPtr(inner, RefKind::Mut) =
                self.rty.get(*l)?.kind()
            {
                return Some(inner.clone());
            }
        }
        self.held
            .iter()
            .find(|(held, _)| held == p)
            .map(|(_, t)| t.clone())
    }

    /// Stores `e` in `p`, the place a `&mut` refers to.
    pub(crate) fn write(&mut self, p: Expr, e: Expr, out: &mut Vec<Stmt>) {
        // The payload of an `Option` is the `Option` itself.
        if let Expr::Local(b) = p
            && let Some((scrutinee, ..)) = self.binders.iter().find(|(_, _, l)| *l == b)
            && *scrutinee != p
        {
            let scrutinee = scrutinee.clone();
            if let Some(target) = self.optional_target(&scrutinee) {
                return self.write_through(p, &target, e, out);
            }
            out.push(Stmt::Set(b, e));
            self.write(scrutinee, Expr::Local(b), out);
            return;
        }
        // A `Some` made for what a `get_mut` gave holds a copy of it.
        if let Expr::Field(some, _) = &p
            && let Expr::Local(b) = &**some
            && let Some((scrutinee, ..)) = self.binders.iter().find(|(_, _, l)| l == b)
            && let Some((of, at)) = found_at(scrutinee)
        {
            out.push(Stmt::Assign(p.clone(), e));
            out.push(Stmt::Assign(Expr::Index(Box::new(of), Box::new(at)), p));
            return;
        }
        // The element a `get_mut` gave, which is there.
        let p = match found_at(&p) {
            Some((of, at)) => Expr::Index(Box::new(of), Box::new(at)),
            None => p,
        };
        // What an `Option` at a place holds.
        let p = match p {
            Expr::Binary("??", held, missing) if diverges(&missing) => *held,
            p => p,
        };
        // BAML's tuples do not change, so a new one takes the place of the old.
        if let Expr::Field(base, f) = &p
            // A `&mut` in a tuple is written through, not replaced.
            && self.through(&p).is_none()
            && let Some((_, len)) = self.tuples.iter().find(|(t, _)| t == &**base)
        {
            let slots = (0..*len).map(|i| base.clone().field(i.to_string()));
            let mut new: Vec<Expr> = slots.collect();
            new[f.parse::<usize>().expect("a tuple field is a number")] = e;
            self.write((**base).clone(), Expr::Tuple(new), out);
            return;
        }
        let Some(target) = self.through(&p) else {
            out.push(match p {
                Expr::Local(l) => Stmt::Set(l, e),
                p => Stmt::Assign(p, e),
            });
            return;
        };
        self.write_through(p, &target, e, out);
    }

    /// `T` when `p` is a local that holds an `Option<&mut T>`.
    fn optional_target(&self, p: &Expr) -> Option<Ty> {
        let Expr::Local(l) = p else {
            return None;
        };
        let (Adt::Option, r) = self.cx.adt_of(self.rty.get(*l)?)? else {
            return None;
        };
        match r.generics.types.iter().next()?.kind() {
            TyKind::Ref(_, t, RefKind::Mut) => Some(t.clone()),
            _ => None,
        }
    }

    /// Stores `e` in what `p`, a copy of a `&mut` to a `target`, refers to.
    fn write_through(&mut self, p: Expr, target: &Ty, e: Expr, out: &mut Vec<Stmt>) {
        match self.cx.pointee(target) {
            Pointee::Copied if self.chosen_written(&p, &e, out) => {}
            Pointee::List => {
                let set = vec!["root".into(), "rstd".into(), "list_set".into()];
                self.cx.need(crate::cx::Support::Std);
                out.push(Stmt::Expr(Expr::Call(set, vec![p, e])));
            }
            Pointee::Struct(r) => {
                let new = self.fresh(Some("new".into()), target.clone(), Origin::Temp);
                out.push(Stmt::Set(new, e));
                for f in self.struct_fields(&r) {
                    let value = Expr::Local(new).field(&f);
                    out.push(Stmt::Assign(p.clone().field(&f), value));
                }
            }
            Pointee::Copied
                if matches!(&p, Expr::Local(_))
                    || matches!(&p, Expr::Field(of, _) if matches!(**of, Expr::Local(_))) =>
            {
                let what = "write through a `&mut` BAML copies".into();
                let hole = Expr::Hole(what, None, self.cx.at.get());
                let store = Expr::Op(crate::ir::Op::StoreItem, vec![p, e, hole]);
                out.push(Stmt::Expr(store));
            }
            Pointee::Copied | Pointee::Opaque => {
                out.push(Stmt::Expr(
                    self.cx.hole("write through a `&mut` BAML copies"),
                ));
            }
        }
    }

    pub(crate) fn struct_fields(&self, r: &TypeDeclRef) -> Vec<String> {
        let TypeDeclKind::Struct(fields) = &self.cx.k.type_decls[r.id].kind else {
            return vec![];
        };
        (0..fields.len())
            .map(|f| self.cx.field_name(r.id, None, FieldId::new(f)))
            .collect()
    }

    /// The value of the place `p`, which a write to `p` leaves as it is.
    pub(crate) fn detached(&mut self, p: &Expr) -> Expr {
        match self.through(p).map(|t| (self.cx.pointee(&t), t)) {
            Some((Pointee::List, _)) => {
                let len = p.clone().method("length", vec![]);
                p.clone().method("slice", vec![Expr::int(0), len])
            }
            Some((Pointee::Struct(r), t)) => {
                let fields = self.struct_fields(&r);
                let values = fields.into_iter().map(|f| {
                    let value = p.clone().field(&f);
                    (f, value)
                });
                Expr::Construct(self.ty(&t), values.collect())
            }
            _ => p.clone(),
        }
    }

    /// Whether `p` is the same place for as long as a borrow of it lasts.
    pub(crate) fn is_stable(&self, p: &Expr) -> bool {
        match p {
            Expr::Local(l) => !self.reassigned.contains(l),
            Expr::Lit(_) => true,
            Expr::Field(base, _) => self.is_stable(base),
            // What an `Option` at a place holds.
            Expr::Binary("??", held, missing) if diverges(missing) => self.is_stable(held),
            Expr::Index(base, i) => self.is_stable(base) && self.is_stable(i),
            Expr::Call(f, xs) if f == &["to_int"] || f == &["to_bigint"] => {
                xs.iter().all(|x| self.is_stable(x))
            }
            e if let Some((of, at)) = found_at(e) => self.is_stable(&of) && self.is_stable(&at),
            Expr::Op(crate::ir::Op::IndexOf | crate::ir::Op::SliceMut, xs) => {
                xs.iter().all(|x| self.is_stable(x))
            }
            _ => false,
        }
    }

    /// Calls `call`, which returns the new values of the arguments at
    /// `in_out` after its result, and stores them. Returns the result.
    pub(crate) fn in_out_call(
        &mut self,
        call: Expr,
        in_out: &[usize],
        args: &[Expr],
        tys: &[Ty],
        output: &Ty,
    ) -> (Vec<Stmt>, Expr) {
        let ret = self.fresh(Some("ret".into()), output.clone(), Origin::Binder);
        let news: Vec<_> = in_out
            .iter()
            .map(|i| self.fresh(Some("new".into()), tys[*i].clone(), Origin::Binder))
            .collect();
        let binds = std::iter::once(ret).chain(news.iter().copied()).collect();
        let mut out = vec![Stmt::LetTuple(binds, call)];
        for (i, new) in in_out.iter().zip(news) {
            self.write(args[*i].clone(), Expr::Local(new), &mut out);
        }
        (out, Expr::Local(ret))
    }
}

/// The type of a function that returns `output`, then each of `news`: a
/// tuple when there are any.
pub(crate) fn in_out_result(output: B, news: impl Iterator<Item = B>) -> B {
    let output = if output == B::Void { B::Null } else { output };
    let mut all: Vec<B> = std::iter::once(output).chain(news).collect();
    match all.len() {
        1 => all.remove(0),
        _ => B::Tuple(all),
    }
}

/// Makes a lambda that returns new values of its arguments, as
/// `Cx::fn_value_ty` has it, return its result alone. Says whether it could:
/// not when it changes an argument.
pub(crate) fn drop_news(lambda: &mut Expr) -> bool {
    let Expr::Lambda(params, B::Tuple(results), body) = lambda else {
        return false;
    };
    let mut changed = false;
    ir::for_each_block(body, &mut |b| {
        for s in b.iter() {
            s.visit_defs(&mut |l| changed |= params.contains(&l));
        }
    });
    let result = results.swap_remove(0);
    let unit = result == B::Null;
    let mut exits = 0;
    ir::block_visit(body, &mut |e| {
        exits +=
            usize::from(matches!(e, Expr::Tuple(xs) if xs.len() > 1 && is_news(&xs[1..], params)));
    });
    let strip = |b: &mut Block, exits: &mut usize| {
        for s in b.iter_mut() {
            let (Stmt::Tail(x) | Stmt::Return(Some(x))) = s else {
                continue;
            };
            let Expr::Tuple(xs) = x else {
                continue;
            };
            if xs.len() < 2 || !is_news(&xs[1..], params) {
                continue;
            }
            *exits -= 1;
            *x = xs.swap_remove(0);
            if unit {
                let tail = matches!(s, Stmt::Tail(_));
                *s = if tail {
                    Stmt::Expr(Expr::null())
                } else {
                    Stmt::Return(None)
                };
            }
        }
    };
    ir::for_each_block(body, &mut |b| strip(b, &mut exits));
    if changed || exits > 0 {
        return false;
    }
    let result = if unit { B::Void } else { result };
    let Expr::Lambda(_, ty, _) = lambda else {
        unreachable!()
    };
    *ty = result;
    true
}

/// Whether `xs` are parameters of `params`, read.
fn is_news(xs: &[Expr], params: &[usize]) -> bool {
    xs.iter()
        .all(|x| matches!(x, Expr::Local(l) if params.contains(l)))
}
