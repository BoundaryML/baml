//! Visits the parts of an AST node.

use std::any::Any;
use std::convert::Infallible;
use std::ops::ControlFlow;

use charon_lib::ast::{AstVisitable, HashConsed, VisitAst, WithCachedTypeInfo};
use charon_lib::utils::hash_cons::HashConsable;
use derive_generic_visitor::Visitor;
use rustc_hash::FxHashSet;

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
