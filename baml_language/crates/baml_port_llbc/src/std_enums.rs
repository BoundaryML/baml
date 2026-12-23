//! The std enums whose variants are classes of `rstd`.

use baml_codegen::Ty as B;
use charon_lib::ast::{GenericParams, TypeDeclRef, TypeVarId};

use crate::cx::{Cx, Support};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StdEnum {
    /// `ops::Bound`.
    Bound,
    /// A `ControlFlow` that is not the result of `Try::branch`.
    Flow,
    /// `task::Poll`.
    Poll,
}

impl StdEnum {
    /// The class of each variant, and the type argument of the enum that its
    /// `value` is of, if it has one.
    fn variants(self) -> &'static [(&'static str, Option<usize>)] {
        match self {
            Self::Bound => &[
                ("Included", Some(0)),
                ("Excluded", Some(0)),
                ("Unbounded", None),
            ],
            Self::Flow => &[("Continue", Some(1)), ("Break", Some(0))],
            Self::Poll => &[("Ready", Some(0)), ("Pending", None)],
        }
    }

    fn support(self) -> Support {
        match self {
            Self::Bound | Self::Flow => Support::Std,
            Self::Poll => Support::Futures,
        }
    }

    /// The class of the variant `v`, where `arg` gives the type arguments.
    pub(crate) fn class(self, v: usize, arg: impl Fn(usize) -> B) -> B {
        let (name, held) = self.variants()[v];
        let name = format!("root.rstd.{name}");
        match held {
            Some(i) => B::Apply(name, vec![arg(i)]),
            None => B::Named(name),
        }
    }
}

impl Cx<'_> {
    /// The class of the variant `v` of the `e` `r`, whose type arguments are
    /// in scope of `g`.
    pub(crate) fn std_variant(
        &self,
        e: StdEnum,
        v: usize,
        r: &TypeDeclRef,
        g: &GenericParams,
    ) -> B {
        self.need(e.support());
        e.class(v, |i| self.ty(&r.generics.types[TypeVarId::new(i)], g))
    }

    /// The type of the `e` `r`: the classes of the variants it can be.
    pub(crate) fn std_enum_ty(&self, e: StdEnum, r: &TypeDeclRef, g: &GenericParams) -> B {
        let variants = e.variants().iter().enumerate();
        let possible = variants.filter(|(_, (_, held))| {
            held.is_none_or(|i| !self.is_never(&r.generics.types[TypeVarId::new(i)]))
        });
        let mut classes: Vec<B> = possible
            .map(|(v, _)| self.std_variant(e, v, r, g))
            .collect();
        match classes.len() {
            1 => classes.remove(0),
            _ => B::Union(classes),
        }
    }
}
