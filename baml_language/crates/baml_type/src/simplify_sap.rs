use std::collections::{HashMap, HashSet};

use crate::{Literal, RealizedTy};

pub fn simplify<N: crate::Head>(
    ty: RealizedTy<N>,
    aliases: &HashMap<N, RealizedTy<N>>,
    recursive_aliases: &HashSet<N>,
) -> RealizedTy<N> {
    simplify_impl(ty, aliases, recursive_aliases, false)
}

pub fn simplify_parse_target<N: crate::Head>(
    ty: RealizedTy<N>,
    aliases: &HashMap<N, RealizedTy<N>>,
    recursive_aliases: &HashSet<N>,
) -> RealizedTy<N> {
    simplify_impl(ty, aliases, recursive_aliases, true)
}

fn simplify_impl<N: crate::Head>(
    ty: RealizedTy<N>,
    aliases: &HashMap<N, RealizedTy<N>>,
    recursive: &HashSet<N>,
    expand_recursive_alias_unions: bool,
) -> RealizedTy<N> {
    match ty {
        RealizedTy::TypeAlias(ref name) => {
            if recursive.contains(name) {
                ty
            } else if let Some(target) = aliases.get(name) {
                simplify_impl(
                    target.clone(),
                    aliases,
                    recursive,
                    expand_recursive_alias_unions,
                )
            } else {
                ty
            }
        }

        RealizedTy::Union(variants) => {
            simplify_union(variants, aliases, recursive, expand_recursive_alias_unions)
        }

        RealizedTy::List(inner) => RealizedTy::List(Box::new(simplify_impl(
            *inner,
            aliases,
            recursive,
            expand_recursive_alias_unions,
        ))),
        RealizedTy::Map { key, value } => RealizedTy::Map {
            key: Box::new(simplify_impl(
                *key,
                aliases,
                recursive,
                expand_recursive_alias_unions,
            )),
            value: Box::new(simplify_impl(
                *value,
                aliases,
                recursive,
                expand_recursive_alias_unions,
            )),
        },

        RealizedTy::Tuple(elements) => RealizedTy::Tuple(
            elements
                .into_iter()
                .map(|e| simplify_impl(e, aliases, recursive, expand_recursive_alias_unions))
                .collect(),
        ),

        _ => ty,
    }
}

fn simplify_union<N: crate::Head>(
    variants: Box<[RealizedTy<N>]>,
    aliases: &HashMap<N, RealizedTy<N>>,
    recursive: &HashSet<N>,
    expand_recursive_alias_unions: bool,
) -> RealizedTy<N> {
    let variants: Vec<RealizedTy<N>> = variants
        .into_iter()
        .map(|v| simplify_impl(v, aliases, recursive, expand_recursive_alias_unions))
        .collect();

    let variants = if expand_recursive_alias_unions {
        expand_recursive_union_aliases(variants, aliases, recursive)
    } else {
        variants
    };

    let variants = flatten_union(variants);

    let variants = dedup_variants(variants);

    let variants = null_to_end(variants);

    if variants.len() == 1 {
        variants
            .into_iter()
            .next()
            .unwrap_or_else(|| unreachable!("a length-1 vec has an element"))
    } else {
        RealizedTy::Union(variants.into())
    }
}

fn expand_recursive_union_aliases<N: crate::Head>(
    variants: Vec<RealizedTy<N>>,
    aliases: &HashMap<N, RealizedTy<N>>,
    recursive: &HashSet<N>,
) -> Vec<RealizedTy<N>> {
    let mut out = Vec::new();
    let mut expanding = HashSet::new();
    for variant in variants {
        expand_recursive_union_alias_variant(variant, aliases, recursive, &mut expanding, &mut out);
    }
    out
}

fn expand_recursive_union_alias_variant<N: crate::Head>(
    variant: RealizedTy<N>,
    aliases: &HashMap<N, RealizedTy<N>>,
    recursive: &HashSet<N>,
    expanding: &mut HashSet<N>,
    out: &mut Vec<RealizedTy<N>>,
) {
    let RealizedTy::TypeAlias(name) = variant else {
        out.push(variant);
        return;
    };

    let Some(RealizedTy::Union(alias_variants)) = aliases.get(&name) else {
        out.push(RealizedTy::TypeAlias(name));
        return;
    };
    if !recursive.contains(&name) || !expanding.insert(name.clone()) {
        out.push(RealizedTy::TypeAlias(name));
        return;
    }

    for member in alias_variants {
        let member = simplify_impl(member.clone(), aliases, recursive, true);
        expand_recursive_union_alias_variant(member, aliases, recursive, expanding, out);
    }
    expanding.remove(&name);
}

fn flatten_union<N: crate::Head>(variants: Vec<RealizedTy<N>>) -> Vec<RealizedTy<N>> {
    let mut out = Vec::new();
    for v in variants {
        match v {
            RealizedTy::Union(inner_variants) => out.extend(inner_variants),
            other => out.push(other),
        }
    }
    out
}

fn dedup_variants<N: crate::Head>(variants: Vec<RealizedTy<N>>) -> Vec<RealizedTy<N>> {
    let mut result: Vec<RealizedTy<N>> = Vec::new();
    for candidate in variants {
        if result
            .iter()
            .any(|existing| is_sap_structural_subtype(&candidate, existing))
        {
            continue;
        }
        result.retain(|existing| !is_sap_structural_subtype(existing, &candidate));
        result.push(candidate);
    }
    result
}

fn null_to_end<N: crate::Head>(variants: Vec<RealizedTy<N>>) -> Vec<RealizedTy<N>> {
    let mut non_null = Vec::new();
    let mut nulls = Vec::new();
    for v in variants {
        if matches!(v, RealizedTy::Null) {
            nulls.push(v);
        } else {
            non_null.push(v);
        }
    }
    non_null.extend(nulls);
    non_null
}

fn is_sap_structural_subtype<N: crate::Head>(sub: &RealizedTy<N>, sup: &RealizedTy<N>) -> bool {
    if sub == sup {
        return true;
    }

    matches!(
        (sub, sup),
        (RealizedTy::Literal(Literal::Int(_), _), RealizedTy::Int)
            | (
                RealizedTy::Literal(Literal::Bigint(_), _),
                RealizedTy::Bigint
            )
            | (RealizedTy::Literal(Literal::Float(_), _), RealizedTy::Float)
            | (
                RealizedTy::Literal(Literal::String(_), _),
                RealizedTy::String
            )
            | (RealizedTy::Literal(Literal::Bool(_), _), RealizedTy::Bool)
    )
}
