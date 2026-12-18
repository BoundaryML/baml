//! `Future`s, as the class `Future` of `support/futures.baml`.
//!
//! What holds any future is one of those: a trait object, a type parameter
//! bounded by `Future`, an `async` block. A type with an impl of `Future` of
//! its own stays what it is, and gives one where any future goes.

use crate::cx::{Cx, Support, is_of};
use crate::ir::{Expr, Origin, Stmt};
use crate::iter::var;
use crate::lower::Lower;
use crate::std_enums::StdEnum;
use crate::std_table::{Mapped, rstd, take};
use crate::visit::VisitOnce;
use baml_codegen::Ty as B;
use charon_lib::ast::{
    AssocTypeId, FnOperand, FnPtr, FnPtrKind, FunDecl, FunDeclId, FunSig, FunSource, GenericArgs,
    GenericParams, Region, TraitDeclRef, TraitRef, TraitRefKind, Ty, TyKind, TypeDeclId,
    TypeDeclRef, TypeSource, TypeVarId,
};
use std::collections::BTreeSet;

pub(crate) const FUTURE: &str = "core::future::future::Future";

/// What a future is in BAML, with the type of what it gives.
pub(crate) enum Held {
    /// A `rstd.Future`.
    Future(B),
    /// A local type, with the `poll` of its impl of `Future`.
    Local(FnPtr, B),
    /// A `rstd.Task`, which a `JoinHandle` of tokio is.
    Task(B),
}

impl Held {
    pub(crate) fn output(self) -> B {
        match self {
            Held::Future(output) | Held::Local(_, output) | Held::Task(output) => output,
        }
    }
}

/// The class for a type of `core::task`.
pub(crate) fn class(key: &str) -> Option<&'static str> {
    Some(match key {
        "core::task::wake::Context" => "Context",
        "core::task::wake::Waker" => "Waker",
        _ => return None,
    })
}

impl Cx<'_> {
    pub(crate) fn future_ty(&self, output: B) -> B {
        self.need(Support::Futures);
        B::Apply("root.rstd.Future".into(), vec![output])
    }

    /// Whether the closure `id` is an `async` block (see [`crate::awaits`]).
    pub(crate) fn is_async(&self, id: TypeDeclId) -> bool {
        let Some(TypeSource::Closure { info }) = self.k.type_decls.get(id).map(|d| &d.src) else {
            return false;
        };
        let imp = self.k.trait_impls.get(info.fn_once_impl.skip_binder.id);
        imp.is_some_and(|i| self.item_key(i.impl_trait.id) == FUTURE)
    }

    /// What `t` is when it is a future, or a pointer to one.
    pub(crate) fn future(&self, t: &Ty, g: &GenericParams) -> Option<Held> {
        match t.kind() {
            TyKind::Ref(_, t, _) => self.future(t, g),
            TyKind::TypeVar(v) => self.bound_output(var(*v), g).map(Held::Future),
            TyKind::DynTrait(p) => {
                let params = &p.binder.params;
                let clause = params.trait_clauses.iter().next()?;
                let output = params.trait_type_constraints.iter().next()?;
                (self.item_key(clause.trait_.skip_binder.id) == FUTURE)
                    .then(|| Held::Future(self.ty(&output.skip_binder.ty, g)))
            }
            TyKind::TraitType(tref, id, _) => self.declared_output(tref, *id, g).map(Held::Future),
            TyKind::Adt(r) => {
                let arg = |i: usize| r.generics.types.get(TypeVarId::new(i));
                if r.builtin.is_some() {
                    return match self.adt(r) {
                        crate::cx::Adt::Box => self.future(arg(0)?, g),
                        _ => None,
                    };
                }
                match self.item_key(r.id).as_str() {
                    "core::pin::Pin" | "alloc::boxed::Box" => self.future(arg(0)?, g),
                    "core::future::ready::Ready" | "core::future::pending::Pending" => {
                        Some(Held::Future(self.ty(arg(0)?, g)))
                    }
                    "core::future::poll_fn::PollFn" => match self.closure_output(arg(0)?, g)? {
                        B::Union(variants) => match variants.first()? {
                            B::Apply(_, held) => Some(Held::Future(held.first()?.clone())),
                            _ => None,
                        },
                        _ => None,
                    },
                    _ if self.is_async(r.id) => {
                        let TypeSource::Closure { info } = &self.k.type_decls[r.id].src else {
                            unreachable!()
                        };
                        let output = info.signature.skip_binder.output.clone();
                        let output = crate::inst::instantiate(output, &r.generics);
                        Some(Held::Future(self.ty(&output, g)))
                    }
                    _ => self.local_future(r, g),
                }
            }
            _ => None,
        }
    }

    /// What a future that is the associated type `id` of a trait gives, as the
    /// trait declares: what an `async fn` of the trait returns is one.
    fn declared_output(&self, of: &TraitRef, id: AssocTypeId, g: &GenericParams) -> Option<B> {
        let declared = self
            .k
            .trait_decls
            .get(of.trait_decl_ref.id)?
            .types
            .get(id)?;
        let mut clauses = declared.skip_binder.implied_clauses.iter();
        clauses.find(|c| self.item_key(c.trait_.skip_binder.id) == FUTURE)?;
        let mut named = declared.params.trait_type_constraints.iter();
        let output = named.find_map(|c| {
            let c = &c.skip_binder;
            let of = c.trait_ref.trait_decl_ref.id;
            (self.item_key(of) == FUTURE).then(|| c.ty.clone())
        })?;
        let output = crate::inst::try_instantiate_in_trait(output, of)?;
        Some(self.ty(&output, g))
    }

    /// The future that a local type is by its impl of `Future`, or that a
    /// type of tokio is which BAML has a form for.
    fn local_future(&self, r: &TypeDeclRef, g: &GenericParams) -> Option<Held> {
        let mapped = crate::tokio_table::ty(&self.item_key(r.id)).is_some();
        let mut impls = self.impls_for(r.id).filter(|imp| {
            (imp.item_meta.is_local || mapped) && self.item_key(imp.impl_trait.id) == FUTURE
        });
        let (imp, mut args) = impls.find_map(|imp| Some((imp, crate::inst::impl_args(imp, r)?)))?;
        let output = imp.types.iter().next()?.skip_binder.value.clone();
        let output = crate::inst::instantiate(output, &args);
        if mapped {
            let output = self.ty(&output, g);
            let held = if crate::tokio_table::is_task(&self.item_key(r.id)) {
                Held::Task
            } else {
                Held::Future
            };
            return Some(held(output));
        }
        let poll = imp.methods.iter().next()?.skip_binder.id;
        // The method has lifetimes of its own.
        let own = &self.k.fun_decls.get(poll)?.generics.regions;
        while args.regions.len() < own.len() {
            args.regions.push(Region::Erased);
        }
        let poll = FnPtr::new(FnPtrKind::Fun(poll), args);
        Some(Held::Local(poll, self.ty(&output, g)))
    }

    /// Whether `f` takes a local type that holds a future of another at `args`:
    /// what it holds is no `rstd.Future`, which `f` would have for any.
    pub(crate) fn wraps_future(&self, f: &FunDecl, args: &GenericArgs) -> bool {
        let clauses = f.generics.trait_clauses.iter().zip(&args.trait_refs);
        let held = clauses.filter_map(|(c, proof)| {
            let bound = &c.trait_.skip_binder;
            let TraitRefKind::TraitImpl(of) = &proof.0.skip_binder.kind else {
                return None;
            };
            let imp = self.k.trait_impls.get(of.id)?;
            let by = imp.impl_trait.generics.types.iter().next()?.as_adt();
            let local = imp.item_meta.is_local && !by.is_some_and(|r| self.is_async(r.id));
            match bound.generics.types.iter().next()?.kind() {
                TyKind::TypeVar(v) if local && self.item_key(bound.id) == FUTURE => Some(var(*v)),
                _ => None,
            }
        });
        let held: BTreeSet<TypeVarId> = held.collect();
        let is_held = |t: &Ty| matches!(t.kind(), TyKind::TypeVar(v) if held.contains(&var(*v)));
        let mut wraps = false;
        for t in &f.signature.inputs {
            t.visit_once(|r: &TypeDeclRef| {
                let d = self.k.type_decls.get(r.id);
                let local = r.builtin.is_none() && d.is_some_and(|d| d.item_meta.is_local);
                // The body of an `async` block is lowered where the block is.
                wraps |= local && !self.is_async(r.id) && r.generics.types.iter().any(is_held);
            });
        }
        wraps
    }

    /// The future that `d` gives when it is an `async fn`: the one type
    /// declared in it that it returns.
    pub(crate) fn own_future<'d>(&self, d: &'d FunDecl) -> Option<&'d TypeDeclRef> {
        let r = d.signature.output.as_adt()?;
        let declared = &self.k.type_decls.get(r.id)?.item_meta.name;
        (self.is_async(r.id) && declared.parent() == Some(&d.item_meta.name)).then_some(r)
    }

    /// What awaiting the future of the `async fn` `d` gives, for the use of
    /// `d` that has the signature `sig`. A binding of `d` gives that: it
    /// drives the future to its end in Rust, as nothing of a future that
    /// Rust holds can cross (see [`Cx::async_fn_of`]).
    pub(crate) fn awaited(&self, d: &FunDecl, sig: &FunSig) -> Option<Ty> {
        self.own_future(d)?;
        let r = sig.output.as_adt()?;
        let TypeSource::Closure { info } = &self.k.type_decls.get(r.id)?.src else {
            return None;
        };
        let output = info.signature.skip_binder.output.clone();
        Some(crate::inst::instantiate(output, &r.generics))
    }

    /// The `async fn` whose future has the body `poll`. What awaits that
    /// future outside the function does not run `poll`: in BAML the future
    /// is a `rstd.Future` that calls the function's binding when it runs.
    pub(crate) fn async_fn_of(&self, poll: FunDeclId) -> Option<FunDeclId> {
        let bodies = self.async_fns.get_or_init(|| {
            let of = |d: &FunDecl| {
                let TypeSource::Closure { info } = &self.k.type_decls[self.own_future(d)?.id].src
                else {
                    return None;
                };
                Some((info.closure_body.id, d.def_id))
            };
            self.k.fun_decls.iter().filter_map(of).collect()
        });
        bodies.get(&poll).copied()
    }

    fn is_future_trait(&self, r: &TraitDeclRef, of: TypeVarId) -> bool {
        is_of(r, of) && self.item_key(r.id) == FUTURE
    }

    /// What the type parameter `id` gives, when `g` bounds it by `Future`:
    /// the type its bounds name, or else the parameter itself, which then
    /// stands for that type.
    fn bound_output(&self, id: TypeVarId, g: &GenericParams) -> Option<B> {
        let mut clauses = g.trait_clauses.iter().map(|c| &c.trait_.skip_binder);
        clauses.find(|r| self.is_future_trait(r, id))?;
        match self.named_output(id, g) {
            Some(t) => Some(self.ty(t, g)),
            None => Some(B::Named(crate::cx::tparam_name(&g.types.get(id)?.name))),
        }
    }

    fn named_output<'g>(&self, id: TypeVarId, g: &'g GenericParams) -> Option<&'g Ty> {
        let mut named = g.trait_type_constraints.iter().map(|c| &c.skip_binder);
        let named = named.find(|c| self.is_future_trait(&c.trait_ref.trait_decl_ref, id))?;
        // `Output = <F as Future>::Output` names nothing.
        let of = self.output_of(&named.ty).map(Ty::kind);
        let itself = matches!(of, Some(TyKind::TypeVar(v)) if var(*v) == id);
        (!itself).then_some(&named.ty)
    }

    /// Whether the bounds of `id` name what it gives, so that BAML has no
    /// such parameter.
    pub(crate) fn has_named_output(&self, id: TypeVarId, g: &GenericParams) -> bool {
        self.named_output(id, g).is_some()
    }

    /// The future whose output `t`, a projection, is.
    fn output_of<'t>(&self, t: &'t Ty) -> Option<&'t Ty> {
        let TyKind::TraitType(tref, ..) = t.kind() else {
            return None;
        };
        let of = &tref.trait_decl_ref;
        (self.item_key(of.id) == FUTURE).then(|| of.generics.types.iter().next())?
    }

    /// `<F as Future>::Output`.
    pub(crate) fn projected_output(&self, t: &Ty, g: &GenericParams) -> Option<B> {
        Some(self.future(self.output_of(t)?, g)?.output())
    }

    /// Whether `f` is a `poll` of a future.
    fn is_poll(&self, f: &FnPtr) -> bool {
        let of = match &*f.kind {
            FnPtrKind::Trait(tref, _) => tref.trait_decl_ref.id,
            FnPtrKind::Fun(f) => match self.k.fun_decls.get(*f).map(|d| &d.src) {
                Some(FunSource::TraitImpl { trait_ref, .. }) => trait_ref.id,
                _ => return false,
            },
        };
        self.item_key(of) == FUTURE
    }
}

/// `x`, the future `held`, as a `rstd.Future`.
pub(crate) fn given(l: &mut Lower, x: Expr, held: &Held) -> Expr {
    match held {
        Held::Future(_) => x,
        Held::Task(output) => {
            let whole = vec![Stmt::Tail(x.method("run", vec![]))];
            let whole = Expr::Lambda(vec![], output.clone(), whole);
            rstd(l, "future", vec![output.clone()], vec![whole])
        }
        Held::Local(poll, output) => {
            let poll = poller(l, x, poll, output);
            rstd(l, "polled", vec![output.clone()], vec![poll])
        }
    }
}

/// `(cx) -> { poll(x, cx) }`, for `x` of a local type.
fn poller(l: &mut Lower, x: Expr, poll: &FnPtr, output: &B) -> Expr {
    let poll = &l.cx.to_copy(poll.clone());
    let FnPtrKind::Fun(id) = *poll.kind else {
        unreachable!("the method of an impl is a function")
    };
    if !l.cx.in_out(id).is_empty() {
        return l.cx.hole("`poll` of a future that BAML copies");
    }
    let signature = (*l.cx.k.fun_decls[id].signature).clone();
    let signature = crate::inst::instantiate(signature, &poll.generics);
    let [this, context] = &signature.inputs[..] else {
        unreachable!("`poll` takes a future and a context")
    };
    let cx = l.fresh(Some("cx".into()), context.clone(), Origin::Lambda);
    // Each call polls the same one.
    let of = l.fresh(Some("future".into()), this.clone(), Origin::User);
    l.prelude.push(Stmt::Set(of, x));
    let call = l.local_call(id, poll, vec![Expr::Local(of), Expr::Local(cx)]);
    let result = B::Union(
        (0..2)
            .map(|v| StdEnum::Poll.class(v, |_| output.clone()))
            .collect(),
    );
    Expr::Lambda(vec![cx], result, vec![Stmt::Tail(call)])
}

/// `x` of type `t`, as what a parameter or a field of type `to` in scope of
/// `params` holds, when that is any future.
pub(crate) fn coerced(
    l: &mut Lower,
    x: Expr,
    t: &Ty,
    to: &Ty,
    params: &GenericParams,
) -> Option<Expr> {
    let Some(Held::Future(_)) = l.cx.future(to, params) else {
        return None;
    };
    Some(match l.cx.future(t, l.g) {
        Some(held) => given(l, x, &held),
        None => {
            let t = l.cx.ty_str(t);
            l.cx.hole(format!("{t} as any future"))
        }
    })
}

/// A call of `poll`: with the future alone, it is an `.await`.
pub(crate) fn poll(l: &mut Lower, f: &FnOperand, args: &[Expr], tys: &[Ty]) -> Option<Mapped> {
    let FnOperand::Regular(f) = f else {
        return None;
    };
    if !l.cx.is_poll(f) {
        return None;
    }
    let held = match l.cx.future(&tys[0], l.g) {
        Some(Held::Future(output)) => Some(Held::Future(output)),
        // The call says more about a local type than the type alone: its
        // output can be a parameter that only the impl's bounds name.
        held => called(l, f).or(held),
    };
    let of = args[0].clone();
    Some(Mapped::Expr(match (held, args) {
        (None, _) => {
            let t = l.cx.ty_str(&tys[0]);
            l.cx.hole(format!("await of {t}"))
        }
        (Some(held), [_]) => run(l, of, held),
        (Some(Held::Future(_)), [_, cx, ..]) => of.method("poll", vec![cx.clone()]),
        // A call of a method of its own.
        _ => return None,
    }))
}

/// Runs `of`, the future `held`, to its end, as an `.await` does.
pub(crate) fn run(l: &mut Lower, of: Expr, held: Held) -> Expr {
    match held {
        Held::Future(_) => whole(&of).unwrap_or_else(|| of.method("run", vec![])),
        Held::Task(_) => of.method("run", vec![]),
        Held::Local(poll, output) => {
            let poll = poller(l, of, &poll, &output);
            rstd(l, "run_polled", vec![output], vec![poll])
        }
    }
}

/// The future of a local type that `f`, a `poll`, is of.
fn called(l: &Lower, f: &FnPtr) -> Option<Held> {
    let (id, args) = crate::inst::callee(l.cx, f)?;
    let polled = crate::inst::signature_of(l.cx, f)?.output;
    let output = polled.as_adt()?.generics.types.iter().next()?;
    let poll = FnPtr::new(FnPtrKind::Fun(id), args);
    Some(Held::Local(poll, l.cx.ty(output, l.g)))
}

/// `e` when `x` is `rstd.future(() -> { e })`.
fn whole(x: &Expr) -> Option<Expr> {
    let Expr::Invoke(f, args) = x else {
        return None;
    };
    match (&**f, args.as_slice()) {
        (Expr::TypeArgs(f, _), [Expr::Lambda(params, _, body)])
            if params.is_empty()
                && matches!(&**f, Expr::Path(p) if p.last().is_some_and(|n| n == "future")) =>
        {
            match body.as_slice() {
                [Stmt::Tail(e)] => Some(e.clone()),
                _ => None,
            }
        }
        _ => None,
    }
}

pub(crate) fn call(l: &mut Lower, key: &str, args: &mut [Expr], dest: &Ty) -> Option<Mapped> {
    let output = |l: &Lower| Some(l.cx.future(dest, l.g)?.output());
    let e = match key {
        "Pin::new"
        | "Pin::new_unchecked"
        | "Pin::as_mut"
        | "Pin::get_mut"
        | "Pin::get_unchecked_mut"
        | "Pin::as_ref"
        | "Pin::get_ref"
        | "Pin::into_inner"
        | "Deref for Pin::deref"
        | "DerefMut for Pin::deref_mut"
        | "From for Pin::from"
        | "Box::into_pin"
        | "IntoFuture for F::into_future" => {
            return Some(Mapped::Alias(take(args, 0)));
        }
        "Box::pin" => return Some(Mapped::Expr(take(args, 0))),
        "Context::waker" => take(args, 0).field("waker"),
        "Context::from_waker" => {
            l.cx.need(Support::Futures);
            let waker = vec![("waker".into(), take(args, 0))];
            Expr::Construct(B::Named("root.rstd.Context".into()), waker)
        }
        "Waker::wake" | "Waker::wake_by_ref" => take(args, 0).method("wake", vec![]),
        "Clone for Waker::clone" => return Some(Mapped::Alias(take(args, 0))),
        "Waker::noop" => {
            l.cx.need(Support::Futures);
            let signal = Expr::Lambda(vec![], B::Void, vec![]);
            let signal = vec![("signal".into(), signal)];
            Expr::Construct(B::Named("root.rstd.Waker".into()), signal)
        }
        "core::future::poll_fn::poll_fn" => {
            let output = output(l)?;
            rstd(l, "polled", vec![output], vec![take(args, 0)])
        }
        "core::future::ready::ready" => {
            let (value, output) = (take(args, 0), output(l)?);
            let whole = Expr::Lambda(vec![], output.clone(), vec![Stmt::Tail(value)]);
            rstd(l, "future", vec![output], vec![whole])
        }
        "Poll::is_ready" | "Poll::is_pending" => {
            l.cx.need(Support::Futures);
            let pending = crate::ir::Pattern::Type(B::Named("root.rstd.Pending".into()));
            let is_pending = key.ends_with("pending");
            let arm = |pat, is: bool| crate::ir::Arm {
                pat,
                guard: None,
                body: vec![Stmt::Tail(Expr::Lit(crate::ir::Lit::Bool(is)))],
            };
            Expr::Match(
                Box::new(take(args, 0)),
                vec![
                    arm(pending, is_pending),
                    arm(crate::ir::Pattern::Wild, !is_pending),
                ],
            )
        }
        _ => return None,
    };
    Some(Mapped::Expr(e))
}
