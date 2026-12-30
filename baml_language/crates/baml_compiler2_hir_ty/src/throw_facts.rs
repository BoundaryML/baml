//! Flattening a `throws` type into its leaf throw facts.

use std::collections::BTreeSet;

use baml_compiler2_ast::Literal;
use baml_type::Ty;

use crate::package_interface::ThrowFact;

/// Flatten a DECLARED `throws` clause into its leaf facts. Unlike
/// `package_interface::flatten_ty_to_facts` (which preserves the surface as
/// written for the caller-facing `callable_throws` sets), the extraction
/// facts widen literal members to their primitives and drop `void` alongside
/// `never` — the shape TIR's solver seeded its nodes with.
pub fn flatten_declared_ty_to_facts(ty: &Ty) -> BTreeSet<ThrowFact> {
    let mut out = BTreeSet::new();
    collect_widened_leaf_types(ty, &mut out);
    out
}

fn collect_widened_leaf_types(ty: &Ty, out: &mut BTreeSet<Ty>) {
    match ty {
        // Compound types: decompose
        Ty::Union(members) => {
            for member in members {
                collect_widened_leaf_types(member, out);
            }
        }
        // Literal types: widen to primitive for throw fact purposes
        Ty::Literal(lit, _) => {
            out.insert(match lit {
                Literal::Int(_) => Ty::Int,
                Literal::Bigint(_) => Ty::Bigint,
                Literal::Float(_) => Ty::Float,
                Literal::String(_) => Ty::String,
                Literal::Bool(_) => Ty::Bool,
            });
        }
        // Bottom: no facts
        Ty::Never => {}
        // Everything else: keep as-is
        _ => {
            out.insert(ty.clone());
        }
    }
}
