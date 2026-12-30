//! Flattening a `throws` type into its leaf throw facts.

use std::collections::BTreeSet;

use baml_compiler2_ast::Literal;
use baml_type::Ty;

use crate::package_interface::ThrowFact;

/// The leaf facts of a thrown type, each literal widened to its primitive.
/// `package_interface::flatten_ty_to_facts` keeps the literals, for the
/// caller-facing `callable_throws` sets.
pub fn flatten_declared_ty_to_facts(ty: &Ty) -> BTreeSet<ThrowFact> {
    let mut out = BTreeSet::new();
    collect_widened_leaf_types(ty, &mut out);
    out
}

fn collect_widened_leaf_types(ty: &Ty, out: &mut BTreeSet<Ty>) {
    match ty {
        Ty::Union(members) => {
            for member in members {
                collect_widened_leaf_types(member, out);
            }
        }
        Ty::Literal(lit, _) => {
            out.insert(match lit {
                Literal::Int(_) => Ty::Int,
                Literal::Bigint(_) => Ty::Bigint,
                Literal::Float(_) => Ty::Float,
                Literal::String(_) => Ty::String,
                Literal::Bool(_) => Ty::Bool,
            });
        }
        Ty::Never => {}
        _ => {
            out.insert(ty.clone());
        }
    }
}
