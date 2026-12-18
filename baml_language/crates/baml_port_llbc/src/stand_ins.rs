//! Values that stand in for those of a type BAML can't implement an
//! interface for: an enum, which is a union of classes, an `Option`, `()`,
//! or a type that shares its BAML type with another that has the interface
//! (`u8` and `i64` are both `int`), or a type parameter that has the
//! interface through an `impl<T: Bound> Trait for T`.
//!
//! A type parameter bounded by an interface takes a class that implements
//! it. So each impl of a ported trait for such a type has a class of its
//! own, which holds a value and whose methods are those of the impl, and a
//! call that gives such a value to a bounded parameter wraps it.

use crate::cx::{Adt, Cx};
use crate::ir::{Expr, Origin, Stmt};
use crate::iter::var;
use crate::lower::Lower;
use crate::visit::VisitOnce;
use baml_codegen::Ty as B;
use charon_lib::ast::{
    DeBruijnVar, GenericArgs, GenericParams, RefKind, TraitImplId, TraitParam, TraitRef,
    TraitRefKind, Ty, TyKind, TypeVarId,
};
use std::collections::BTreeMap;

/// What makes the value of a type parameter one with its interface.
#[derive(Clone)]
enum How {
    /// The class for an impl, with its type arguments, around the value,
    /// whose parts may need the same first.
    Class(B, Option<Box<How>>),
    /// The call of this function of `rstd`, which makes a value of the type.
    Made(B, &'static str),
    /// It is done to each item, of this type, of a list.
    Each(Ty, Box<How>),
    /// It is done to what an `Option` of this type holds.
    Present(Ty, Box<How>),
}

/// A type parameter's argument, and the BAML type that goes for it.
struct StandIn {
    how: How,
    ty: B,
    /// Whether the value runs the methods of another impl without it.
    misled: bool,
}

const UNREACHED: &str = "value whose type shares its BAML type with another that has the trait";

const UNMET: &str = "value of a type whose impl has no `implements`";

const UNWRAPPED: &str = "value that needs a class to stand in for it where the call can't make one";

/// `T` of a clause `T: Trait`.
fn bounded(c: &TraitParam) -> Option<TypeVarId> {
    let of = c.trait_.skip_binder.generics.types.iter().next()?;
    match of.kind() {
        TyKind::TypeVar(v) => Some(var(*v)),
        _ => None,
    }
}

/// The Rust types one impl serves as well as another does, when both are for
/// types of the same family.
fn family(cx: &Cx, t: &Ty) -> Option<u8> {
    match t.kind() {
        TyKind::Slice(..) => Some(1),
        TyKind::Adt(r) => match cx.adt(r) {
            Adt::Vec => Some(1),
            Adt::Str | Adt::String => Some(0),
            _ => None,
        },
        _ => None,
    }
}

impl Cx<'_> {
    /// The type the impl `id` is for.
    fn implementor(&self, id: TraitImplId) -> Option<&Ty> {
        let mut of = self.k.trait_impls.get(id)?.impl_trait.generics.types.iter();
        of.next()
    }

    /// Whether BAML dispatches a value of type `ty` to the impl `id`.
    fn dispatches(&self, id: TraitImplId, ty: &B) -> bool {
        let of = self.k.trait_impls[id].impl_trait.id;
        let key = (of, crate::traits::head(ty));
        self.dispatched.borrow().get(&key).is_some_and(|found| {
            let family = |id| self.implementor(id).and_then(|t| family(self, t));
            *found == id || family(*found).is_some_and(|f| Some(f) == family(id))
        })
    }

    /// The class that stands in for values of the type the impl `id` is for.
    pub(crate) fn stand_in_class(&self, id: TraitImplId) -> String {
        let imp = &self.k.trait_impls[id];
        let key = self.item_key(id);
        let name = key.rsplit("::").next().unwrap_or(&key);
        let name = crate::inst::mangle(name.strip_prefix("impl_").unwrap_or(name));
        let ns = self.ns_of(imp.def_id);
        self.stand_ins.borrow_mut().insert(id);
        Self::qualify(&ns, &format!("{name}_{}", id.index()))
    }
}

impl Lower<'_, '_> {
    /// What to do to a value of type `t` for a parameter whose bound `proof`
    /// shows `t` meets. `Ok(None)` when nothing is, `Err` when BAML has no
    /// way to.
    fn stand_in(&self, t: &Ty, proof: &TraitRef) -> Result<Option<StandIn>, ()> {
        let TraitRefKind::TraitImpl(r) = &proof.kind else {
            return Ok(None);
        };
        let cx = self.cx;
        if let Some(of) = cx.io_trait(proof.trait_decl_ref.id) {
            return Ok(cx.io_class(t).and_then(|(class, make)| {
                let ty = B::Named(format!("root.rstd.{class}"));
                of.classes
                    .iter()
                    .any(|(name, _)| *name == class)
                    .then(|| StandIn {
                        how: How::Made(ty.clone(), make),
                        ty,
                        misled: true,
                    })
            }));
        }
        let imp = &cx.k.trait_impls[r.id];
        let self_ty = cx.implementor(r.id).ok_or(())?;
        // Each type argument of the impl with bounds, and the proofs of them.
        let clauses = imp.generics.trait_clauses.iter_enumerated();
        let mut parts: BTreeMap<TypeVarId, StandIn> = BTreeMap::new();
        for (i, c) in clauses {
            if !cx.is_local_trait(c.trait_.skip_binder.id) {
                continue;
            }
            let Some(v) = bounded(c) else {
                continue;
            };
            let proof = &r.generics.trait_refs.get(i).ok_or(())?.0.skip_binder;
            let of = r.generics.types.get(v).ok_or(())?;
            if let Some(part) = self.stand_in(of, proof)?
                && parts.insert(v, part).is_some()
            {
                return Err(());
            }
        }
        let item = |t: &Ty| match t.kind() {
            TyKind::TypeVar(v) => Some(var(*v)),
            _ => None,
        };
        let peeled = crate::std_table::peeled(t);
        // An impl that forwards to what the type refers to.
        let pointee = match self_ty.kind() {
            TyKind::TypeVar(_) if !parts.is_empty() => return Err(()),
            // Each type that has an `impl<T: Bound> Trait for T` has an
            // `implements` of its own, which a type parameter has none of.
            TyKind::TypeVar(_) if !matches!(peeled.kind(), TyKind::TypeVar(_)) => return Ok(None),
            TyKind::TypeVar(_) => None,
            TyKind::Ref(_, t, RefKind::Shared) => Some(t),
            TyKind::Ref(..) => return if parts.is_empty() { Ok(None) } else { Err(()) },
            TyKind::Adt(a) if matches!(cx.adt(a), Adt::Box | Adt::Shared) => {
                a.generics.types.iter().next()
            }
            TyKind::Adt(a) if crate::cows::is_cow(cx, self_ty) => a.generics.types.iter().next(),
            _ => None,
        };
        if let Some(pointee) = pointee {
            if parts.is_empty() {
                return Ok(None);
            }
            let v = item(pointee).ok_or(())?;
            return Ok(parts.remove(&v));
        }
        let ty = self.ty(peeled);
        // The one part that changes, when the type is made of it alone.
        let inner = match (parts.pop_first(), parts.is_empty()) {
            (None, _) => None,
            (Some((v, part)), true) => {
                let of = r.generics.types[v].clone();
                let how = match self_ty.kind() {
                    TyKind::Array(t, ..) | TyKind::Slice(t, _) if item(t) == Some(v) => {
                        How::Each(of, Box::new(part.how))
                    }
                    TyKind::Adt(a) if a.generics.types.iter().next().and_then(item) == Some(v) => {
                        match cx.adt(a) {
                            Adt::Vec => How::Each(of, Box::new(part.how)),
                            Adt::Option if !cx.needs_some(&of) => {
                                How::Present(of, Box::new(part.how))
                            }
                            _ => return Err(()),
                        }
                    }
                    _ => return Err(()),
                };
                Some((v, how, part.ty))
            }
            _ => return Err(()),
        };
        if cx.dispatches(r.id, &ty) {
            return match inner {
                None => Ok(None),
                Some((_, how @ How::Each(..), item)) => Ok(Some(StandIn {
                    how,
                    ty: B::Array(Box::new(item)),
                    misled: true,
                })),
                Some(_) => Err(()),
            };
        }
        let mut args = vec![];
        for v in imp.generics.types.indices() {
            if cx.is_erased(v, &imp.generics) {
                return Err(());
            }
            args.push(match &inner {
                Some((changed, _, ty)) if *changed == v => ty.clone(),
                _ => self.ty(&r.generics.types[v]),
            });
        }
        let class = cx.stand_in_class(r.id);
        // A marker's value says nothing of the type it stands for.
        let value = cx.ty(self_ty, &imp.generics);
        let params = cx.fn_type_params(&imp.generics, 0);
        let fixed = |p: &baml_codegen::TypeParam| {
            value.any(&mut |t| matches!(t, B::Named(n) if *n == p.name))
        };
        if !params.iter().all(fixed) {
            cx.explicit_construct.borrow_mut().insert(class.clone());
        }
        let ty = if args.is_empty() {
            B::Named(class)
        } else {
            B::Apply(class, args)
        };
        Ok(Some(StandIn {
            how: How::Class(ty.clone(), inner.map(|(_, how, _)| Box::new(how))),
            ty,
            misled: self.has_other(t, proof),
        }))
    }

    /// Whether BAML would dispatch a `t` to some impl of the trait that `proof`
    /// is of, though not to the one Rust does.
    fn has_other(&self, t: &Ty, proof: &TraitRef) -> bool {
        let ty = self.ty(crate::std_table::peeled(t));
        let key = (proof.trait_decl_ref.id, crate::traits::head(&ty));
        self.cx.dispatched.borrow().contains_key(&key)
    }

    /// The reference or box `e` of type `t`, as the trait object that `proof`
    /// is of.
    pub(crate) fn as_object(&mut self, e: Expr, t: &Ty, proof: &TraitRef) -> Expr {
        let held = match t.kind() {
            TyKind::Ref(_, t, _) => t,
            TyKind::Adt(r) if matches!(self.cx.adt(r), Adt::Box | Adt::Shared) => {
                match r.generics.types.iter().next() {
                    Some(t) => t,
                    None => return e,
                }
            }
            _ => return e,
        };
        if !self.cx.is_local_trait(proof.trait_decl_ref.id) {
            // What is read through the object is gone from the slice too.
            return match e {
                _ if !crate::cx::is_byte_slice(held) => e,
                Expr::Local(l) if self.used_once.contains(&l) => {
                    crate::std_table::rstd(self, "slice_reader", vec![], vec![e])
                }
                _ => self
                    .cx
                    .hole("`&mut dyn Read` of a slice that is used again"),
            };
        }
        match self.stand_in(held, proof) {
            Ok(Some(_)) if matches!(t.kind(), TyKind::Ref(_, _, RefKind::Mut)) => self
                .cx
                .hole("`&mut dyn` of a value that needs a class to stand in for it"),
            Ok(Some(with)) => self.made(&with.how, e),
            Err(()) if self.has_other(held, proof) => self.cx.hole(UNREACHED),
            Ok(None) | Err(()) => e,
        }
    }

    fn made(&mut self, how: &How, e: Expr) -> Expr {
        match how {
            How::Class(class, part) => {
                let e = match part {
                    Some(part) => self.made(part, e),
                    None => e,
                };
                Expr::Construct(class.clone(), vec![("value".into(), e)])
            }
            How::Made(_, f) => crate::std_table::rstd(self, f, vec![], vec![e]),
            How::Each(item, part) => {
                let x = self.fresh(Some("x".into()), item.clone(), Origin::Lambda);
                let made = self.made(part, Expr::Local(x));
                let ty = part.ty();
                e.method(
                    "map",
                    vec![Expr::Lambda(vec![x], ty, vec![Stmt::Tail(made)])],
                )
            }
            How::Present(item, part) => {
                let x = self.fresh(None, item.clone(), Origin::Lambda);
                let made = self.made(part, Expr::Local(x));
                let ty = part.ty();
                let make = Expr::Lambda(vec![x], ty.clone(), vec![Stmt::Tail(made)]);
                let of = self.ty(item);
                crate::std_table::rstd(self, "option_map", vec![of, ty], vec![e, make])
            }
        }
    }

    /// Wraps those of `args` that go to a type parameter bounded by an
    /// interface their own type has no implementation of, and gives the type
    /// argument each such parameter has then. `own` tells the parameters of
    /// the function from those around it.
    pub(crate) fn stand_ins(
        &mut self,
        g: &GenericParams,
        (inputs, output): (&[Ty], &Ty),
        given: &GenericArgs,
        own: impl Fn(&DeBruijnVar<TypeVarId>) -> bool,
        args: &mut [Expr],
    ) -> BTreeMap<TypeVarId, B> {
        let mut found: BTreeMap<TypeVarId, Option<StandIn>> = BTreeMap::new();
        // Whether an argument would run the methods of another impl.
        let mut unreached = false;
        // Whether one is of a type BAML has no `implements` for.
        let mut unmet = false;
        for (i, c) in g.trait_clauses.iter_enumerated() {
            let (Some(v), Some(proof)) = (bounded(c), given.trait_refs.get(i)) else {
                continue;
            };
            if !self.cx.is_interface(c.trait_.skip_binder.id) {
                continue;
            }
            let Some(t) = given.types.get(v) else {
                continue;
            };
            // A class has one interface.
            let first = !found.contains_key(&v);
            let proof = &proof.0.skip_binder;
            if let TraitRefKind::TraitImpl(r) = &proof.kind
                && self.cx.unmet.borrow().contains(&r.id)
            {
                unmet = true;
            }
            let with = self.stand_in(t, proof);
            if with.is_err() && self.has_other(t, proof) {
                unreached = true;
            }
            found.insert(v, with.ok().flatten().filter(|_| first));
        }
        // Whether one that is no enum has no impl without its class, which
        // the call can't make of what it gives, or of what the function
        // gives back.
        let mut unwrapped = false;
        let mut tys = BTreeMap::new();
        for (v, with) in found {
            let Some(with) = with else {
                continue;
            };
            let is = |t: &Ty| matches!(t.kind(), TyKind::TypeVar(x) if own(x) && var(*x) == v);
            let hows: Option<Vec<Option<How>>> = if holds(output, &is) {
                None
            } else {
                inputs
                    .iter()
                    .map(|t| within(self.cx, t, &is, &given.types[v], &with.how))
                    .collect()
            };
            let Some(hows) = hows else {
                unreached |= with.misled;
                // A value BAML has narrowed to one variant of an enum has
                // that variant's class.
                let is_enum = matches!(crate::std_table::peeled(&given.types[v]).kind(),
                    TyKind::Adt(r) if matches!(self.cx.adt(r), Adt::DataEnum(_)));
                unwrapped |= matches!(with.how, How::Class(..)) && !is_enum;
                continue;
            };
            for (arg, how) in args.iter_mut().zip(hows) {
                if let Some(how) = how {
                    let e = std::mem::replace(arg, Expr::null());
                    *arg = self.made(&how, e);
                }
            }
            tys.insert(v, with.ty);
        }
        if unreached || unwrapped || unmet {
            let hole = self.cx.hole(match (unreached, unmet) {
                (true, _) => UNREACHED,
                (false, true) => UNMET,
                (false, false) => UNWRAPPED,
            });
            if let Some(arg) = args.first_mut() {
                *arg = hole;
            }
        }
        tys
    }
}

impl How {
    /// The type of what it makes.
    fn ty(&self) -> B {
        match self {
            How::Class(ty, _) | How::Made(ty, _) => ty.clone(),
            How::Each(_, part) => B::Array(Box::new(part.ty())),
            How::Present(_, part) => B::Optional(Box::new(part.ty())),
        }
    }
}

fn mentions(t: &Ty, is: &impl Fn(&Ty) -> bool) -> bool {
    let mut found = false;
    t.visit_once(|t: &Ty| found |= is(t));
    found
}

/// Whether a value of type `t` has in it one of the type that `is` holds
/// for. A type the trait of that one gives (`T::Value`) is the same for the
/// class that stands in for it, which gives what the impl does.
fn holds(t: &Ty, is: &impl Fn(&Ty) -> bool) -> bool {
    match t.kind() {
        TyKind::TraitType(of, ..) => {
            let mut types = of.trait_decl_ref.generics.types.iter();
            !types.next().is_some_and(is) && mentions(t, is)
        }
        TyKind::Adt(r) => r.generics.types.iter().any(|t| holds(t, is)),
        TyKind::Ref(_, t, _) | TyKind::Array(t, ..) | TyKind::Slice(t, _) => holds(t, is),
        _ => mentions(t, is),
    }
}

/// What to do to an argument for a parameter of type `t`, so that `how` is
/// done to the `arg`s in it: `Some(None)` when it has none, `None` when they
/// can't be reached.
#[expect(
    clippy::option_option,
    reason = "nothing to do is not the same as no way to do it"
)]
fn within(cx: &Cx, t: &Ty, is: &impl Fn(&Ty) -> bool, arg: &Ty, how: &How) -> Option<Option<How>> {
    if is(t) {
        return Some(Some(how.clone()));
    }
    if !holds(t, is) {
        return Some(None);
    }
    let inner = |t: &Ty| within(cx, t, is, arg, how)?.map(Box::new);
    match t.kind() {
        TyKind::Ref(_, t, RefKind::Shared) => within(cx, t, is, arg, how),
        TyKind::Array(t, ..) | TyKind::Slice(t, _) if is(t) => {
            Some(Some(How::Each(arg.clone(), inner(t)?)))
        }
        TyKind::Adt(r) => {
            let of = r.generics.types.iter().next()?;
            match cx.adt(r) {
                Adt::Box | Adt::Shared => within(cx, of, is, arg, how),
                Adt::Vec if is(of) => Some(Some(How::Each(arg.clone(), inner(of)?))),
                Adt::Option if is(of) && !cx.needs_some(arg) => {
                    Some(Some(How::Present(arg.clone(), inner(of)?)))
                }
                _ => None,
            }
        }
        _ => None,
    }
}
