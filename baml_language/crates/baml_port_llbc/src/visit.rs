//! Visits the parts of an AST node.

use std::any::{Any, TypeId};
use std::convert::Infallible;
use std::ops::ControlFlow;

use charon_lib::ast::llbc_ast::ExprBody;
use charon_lib::ast::{
    AstVisitable, Body, FunDecl, HashConsed, Span, TranslatedCrate, VisitAst, WithCachedTypeInfo,
};
use charon_lib::utils::hash_cons::HashConsable;
use derive_generic_visitor::Visitor;
use rayon::prelude::*;
use rustc_hash::FxHashSet;

/// Calls `f` on the body of every function of `k` that has one and that
/// `within` holds for, many at a time: a rewrite of one body that reads no
/// other gives the same whichever order they are done in.
pub(crate) fn each_body_mut(
    k: &mut TranslatedCrate,
    within: impl Fn(&FunDecl) -> bool,
    f: impl Fn(&mut ExprBody) + Send + Sync,
) {
    let bodies: Vec<&mut ExprBody> = (k.fun_decls.iter_mut())
        .filter(|d| within(d))
        .filter_map(|d| match &mut d.body {
            Body::Structured(body) => Some(body),
            _ => None,
        })
        .collect();
    bodies.into_par_iter().for_each(f);
}

pub(crate) trait VisitOnce: AstVisitable + Sized {
    /// Calls `f` on every `T` in `self`, `self` included, outermost first.
    /// Equal types are one shared value, and so are equal trait proofs: what
    /// is inside one is visited the first time only, where `dyn_visit` goes
    /// through it each time it is mentioned.
    fn visit_once<T: AstVisitable>(&self, f: impl FnMut(&T)) {
        let mut visitor = Once {
            f,
            seen: FxHashSet::default(),
            of: std::marker::PhantomData,
        };
        let ControlFlow::Continue(()) = VisitAst::visit(&mut visitor, self);
    }
}

impl<X: AstVisitable> VisitOnce for X {}

struct Once<T, F> {
    f: F,
    /// The addresses of the shared values already visited.
    seen: FxHashSet<usize>,
    of: std::marker::PhantomData<fn(&T)>,
}

impl<T, F> Visitor for Once<T, F> {
    type Break = Infallible;
}

impl<T: AstVisitable, F: FnMut(&T)> VisitAst for Once<T, F> {
    fn visit<X: AstVisitable>(&mut self, x: &X) -> ControlFlow<Infallible> {
        if let Some(x) = (x as &dyn Any).downcast_ref::<T>() {
            (self.f)(x);
        }
        // Nothing asked for is inside a span, and Charon keeps the wide
        // ones behind a lock that every thread would wait for.
        if TypeId::of::<X>() == TypeId::of::<Span>() {
            return ControlFlow::Continue(());
        }
        x.drive(self)
    }

    fn visit_with_cached_type_info<X: AstVisitable + HashConsable>(
        &mut self,
        x: &HashConsed<WithCachedTypeInfo<X>>,
    ) -> ControlFlow<Infallible> {
        if self.seen.insert(std::ptr::from_ref(x.inner()) as usize) {
            self.visit_inner(x)
        } else {
            ControlFlow::Continue(())
        }
    }
}
