//! Flattening a `throws` type into its leaf throw facts.

use std::collections::BTreeSet;

use baml_compiler2_ast::Literal;
use baml_type::Ty;

use crate::package_interface::{ThrowFact, flatten_ty_to_facts};

/// [`flatten_ty_to_facts`] with each literal widened to its primitive, which
/// the caller-facing `callable_throws` sets keep.
pub fn flatten_declared_ty_to_facts(ty: &Ty) -> BTreeSet<ThrowFact> {
    let widen = |fact| match fact {
        Ty::Literal(Literal::Int(_), _) => Ty::Int,
        Ty::Literal(Literal::Bigint(_), _) => Ty::Bigint,
        Ty::Literal(Literal::Float(_), _) => Ty::Float,
        Ty::Literal(Literal::String(_), _) => Ty::String,
        Ty::Literal(Literal::Bool(_), _) => Ty::Bool,
        other => other,
    };
    flatten_ty_to_facts(ty).into_iter().map(widen).collect()
}
