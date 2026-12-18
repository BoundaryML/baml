//! An `Option` of a type that can be null holds its value in a `Some`. A
//! generic function goes by the type it names: an `Option<K::Value>` has a
//! `Some` when some impl gives a `Value` that can be null. A caller that
//! knows the type goes by that, so what such a call gives is made what the
//! caller holds.

use crate::cx::Adt;
use crate::ir::Expr;
use crate::lower::Lower;
use crate::std_table::{peeled, rstd};
use charon_lib::ast::{Ty, TyKind};

/// How what a function declares differs from what its caller holds.
#[derive(PartialEq)]
enum Held {
    Same,
    /// An `Option` with a `Some` that the caller has none for.
    Some,
    /// The same in the `Ok` of a `Result`.
    OkSome,
    /// A difference there is no conversion for.
    Other,
}

impl Lower<'_, '_> {
    fn held(&self, declared: &Ty, actual: &Ty) -> Held {
        let (declared, actual) = (peeled(declared), peeled(actual));
        let (TyKind::Adt(d), TyKind::Adt(a)) = (declared.kind(), actual.kind()) else {
            return Held::Same;
        };
        let adt = self.cx.adt(d);
        if adt != self.cx.adt(a) {
            return Held::Same;
        }
        let mut parts = d.generics.types.iter().zip(a.generics.types.iter());
        let first = parts.next();
        let rest = parts.all(|(d, a)| self.held(d, a) == Held::Same);
        match (adt, first) {
            (Adt::Option, Some((d, a))) => match (self.cx.needs_some(d), self.cx.needs_some(a)) {
                (true, false) if self.held(d, a) == Held::Same => Held::Some,
                (with, without) if with == without && self.held(d, a) == Held::Same => Held::Same,
                _ => Held::Other,
            },
            (Adt::Result, Some((d, a))) => match self.held(d, a) {
                Held::Same if rest => Held::Same,
                Held::Some if rest => Held::OkSome,
                _ => Held::Other,
            },
            (_, Some((d, a))) if !rest || self.held(d, a) != Held::Same => Held::Other,
            _ => Held::Same,
        }
    }

    /// `e`, which a function gives as the `declared` of its signature, as
    /// the caller holds it, an `actual`.
    pub(crate) fn held_as(&self, e: Expr, declared: &Ty, actual: &Ty) -> Expr {
        match self.held(declared, actual) {
            Held::Same => e,
            Held::Some => rstd(self, "some_value", vec![], vec![e]),
            Held::OkSome => rstd(self, "ok_some_value", vec![], vec![e]),
            Held::Other => self
                .cx
                .hole("call that gives an `Option` its function holds another way"),
        }
    }
}
