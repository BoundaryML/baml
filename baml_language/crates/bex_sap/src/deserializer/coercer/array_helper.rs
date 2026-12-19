use super::{ParsingContext, ParsingError};
use crate::{
    baml_value::BamlValue,
    deserializer::{deserialize_flags::Flag, types::BamlValueWithFlags},
    sap_model::{TyResolvedRef, TypeIdent},
};

fn is_sequence<N: TypeIdent>(value: &BamlValueWithFlags<'_, '_, '_, N>) -> bool {
    matches!(&value.value, BamlValue::Array(..) | BamlValue::Tuple(..))
}

fn is_single_to_array<N: TypeIdent>(value: &BamlValueWithFlags<'_, '_, '_, N>) -> bool {
    is_sequence(value)
        && value
            .conditions()
            .flags
            .iter()
            .any(|f| matches!(f, Flag::SingleToArray))
}

pub(super) fn defers_to_perfect_tuple<N: TypeIdent>(
    value: &BamlValueWithFlags<'_, '_, '_, N>,
) -> bool {
    matches!(&value.value, BamlValue::Array(..)) && !is_single_to_array(value)
}

pub(super) fn is_array_tuple<N: TypeIdent>(value: &BamlValueWithFlags<'_, '_, '_, N>) -> bool {
    matches!(&value.value, BamlValue::Tuple(..)) && !is_single_to_array(value)
}

pub(super) fn coerce_array_to_singular<'s, 'v, 't, N: TypeIdent>(
    ctx: &ParsingContext<'s, 'v, 't, N>,
    target: TyResolvedRef<'t, N>,
    items: impl IntoIterator<Item = &'v crate::jsonish::Value<'s>>,
    coercion: &dyn Fn(
        &'v crate::jsonish::Value<'s>,
    ) -> Result<Option<BamlValueWithFlags<'s, 'v, 't, N>>, ParsingError>,
) -> Result<Option<BamlValueWithFlags<'s, 'v, 't, N>>, ParsingError> {
    let parsed: Vec<_> = items.into_iter().map(coercion).collect();

    let Some(mut best) = pick_best(ctx, target, parsed)? else {
        return Ok(None);
    };

    best.add_flag(Flag::FirstMatch(0, vec![]));

    Ok(Some(best))
}

#[allow(clippy::needless_pass_by_value)]
pub(super) fn pick_best<'s, 'v, 't, N: TypeIdent>(
    ctx: &ParsingContext<'s, 'v, 't, N>,
    target: TyResolvedRef<'t, N>,
    res: Vec<Result<Option<BamlValueWithFlags<'s, 'v, 't, N>>, ParsingError>>,
) -> Result<Option<BamlValueWithFlags<'s, 'v, 't, N>>, ParsingError> {
    let mut saw_deferred = false;
    let res: Vec<Result<BamlValueWithFlags<'s, 'v, 't, N>, ParsingError>> = res
        .into_iter()
        .filter_map(|r| match r {
            Ok(None) => {
                saw_deferred = true;
                None
            }
            Ok(Some(v)) => Some(Ok(v)),
            Err(e) => Some(Err(e)),
        })
        .collect();

    if saw_deferred && res.iter().all(Result::is_err) {
        return Ok(None);
    }
    if res.is_empty() {
        return Err(ctx.error_unexpected_empty_array(&target));
    }
    if res.len() == 1 {
        return res.into_iter().next().unwrap().map(Some);
    }

    let res_index = (0..res.len())
        .map(|i| match res[i] {
            Ok(ref v) => (i, v.score()),
            Err(_) => (i, i32::MAX),
        })
        .collect::<Vec<_>>();

    let all_valid_scores = res_index
        .iter()
        .filter_map(|&(i, score)| match res.get(i) {
            Some(Ok(r)) => Some((
                i,
                score,
                match &r.value {
                    BamlValue::Array(arr) => {
                        arr.value.is_empty()
                            && r.meta
                                .flags
                                .flags
                                .iter()
                                .any(|f| matches!(f, Flag::SingleToArray))
                    }
                    _ => false,
                },
                r,
            )),
            _ => None,
        })
        .collect::<Vec<_>>();

    let best = all_valid_scores.into_iter().min_by(
        |&(a, a_score, a_default, a_val), &(b, b_score, b_default, b_val)| {
            if is_sequence(a_val) && is_sequence(b_val) {
                let a_is_single = is_single_to_array(a_val);
                let b_is_single = is_single_to_array(b_val);

                match (a_is_single, b_is_single) {
                    (true, false) => return std::cmp::Ordering::Greater,
                    (false, true) => return std::cmp::Ordering::Less,
                    _ => {
                        if let (BamlValue::Array(arr_a), BamlValue::Array(arr_b)) =
                            (&a_val.value, &b_val.value)
                        {
                            let a_has_markdown_string = false;
                            let b_has_markdown_string = false;

                            match (a_has_markdown_string, b_has_markdown_string) {
                                (true, false) => return std::cmp::Ordering::Greater,
                                (false, true) => return std::cmp::Ordering::Less,
                                _ => {}
                            }

                            let unparseables_a = a_val
                                .conditions()
                                .flags
                                .iter()
                                .filter(|f| matches!(f, Flag::ArrayItemParseError(..)))
                                .count();
                            let unparseables_b = b_val
                                .conditions()
                                .flags
                                .iter()
                                .filter(|f| matches!(f, Flag::ArrayItemParseError(..)))
                                .count();
                            match (unparseables_a, unparseables_b) {
                                (0, b) if b > 0 && arr_b.value.is_empty() => {
                                    return std::cmp::Ordering::Less;
                                }
                                (a, 0) if a > 0 && arr_a.value.is_empty() => {
                                    return std::cmp::Ordering::Greater;
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }

            if !is_sequence(a_val) && is_single_to_array(b_val) {
                return std::cmp::Ordering::Less;
            }
            if is_single_to_array(a_val) && !is_sequence(b_val) {
                return std::cmp::Ordering::Greater;
            }

            if let (BamlValue::Class(cls_a), BamlValue::Class(cls_b)) = (&a_val.value, &b_val.value)
            {
                let a_props = &cls_a.value;
                let b_props = &cls_b.value;

                if matches!(target, TyResolvedRef::Union(_)) {
                    let a_is_coerced_string = a_props.len() == 1
                        && a_props
                            .iter()
                            .all(|(_, val)| matches!(&val.value, BamlValue::String(..)));

                    let b_is_coerced_string = b_props.len() == 1
                        && b_props
                            .iter()
                            .all(|(_, val)| matches!(&val.value, BamlValue::String(..)));

                    match (a_is_coerced_string, b_is_coerced_string) {
                        (true, false) => return std::cmp::Ordering::Greater,
                        (false, true) => return std::cmp::Ordering::Less,
                        _ => {}
                    }
                }

                let a_is_default = a_val.conditions().flags.iter().any(|f| {
                    matches!(
                        f,
                        Flag::DefaultFromNoValue | Flag::DefaultFromInProgress(..)
                    )
                });
                let b_is_default = b_val.conditions().flags.iter().any(|f| {
                    matches!(
                        f,
                        Flag::DefaultFromNoValue | Flag::DefaultFromInProgress(..)
                    )
                });

                match (a_is_default, b_is_default) {
                    (true, false) => return std::cmp::Ordering::Greater,
                    (false, true) => return std::cmp::Ordering::Less,
                    _ => {}
                }
            }

            if !a_val.is_composite()
                && b_val.is_composite()
                && a_val
                    .conditions()
                    .flags
                    .iter()
                    .any(|f| matches!(f, Flag::JsonToString(..) | Flag::FirstMatch(_, _)))
            {
                return std::cmp::Ordering::Greater;
            }

            if a_val.is_composite()
                && !b_val.is_composite()
                && b_val
                    .conditions()
                    .flags
                    .iter()
                    .any(|f| matches!(f, Flag::JsonToString(..) | Flag::FirstMatch(_, _)))
            {
                return std::cmp::Ordering::Less;
            }

            let a_is_incomplete = a_val
                .conditions()
                .flags
                .iter()
                .any(|f| matches!(f, Flag::Incomplete));
            let b_is_incomplete = b_val
                .conditions()
                .flags
                .iter()
                .any(|f| matches!(f, Flag::Incomplete));
            match (a_is_incomplete, b_is_incomplete) {
                (true, false) => return std::cmp::Ordering::Greater,
                (false, true) => return std::cmp::Ordering::Less,
                _ => {}
            }

            match a_default.cmp(&b_default) {
                std::cmp::Ordering::Equal => match a_score.cmp(&b_score) {
                    std::cmp::Ordering::Equal => a.cmp(&b),
                    std::cmp::Ordering::Less => std::cmp::Ordering::Less,
                    std::cmp::Ordering::Greater => std::cmp::Ordering::Greater,
                },
                std::cmp::Ordering::Less => std::cmp::Ordering::Less,
                std::cmp::Ordering::Greater => std::cmp::Ordering::Greater,
            }
        },
    );

    match best {
        Some((i, _, _, v)) => {
            let mut v = v.clone();
            if res.len() > 1 {
                let has_union_match = v
                    .conditions()
                    .flags
                    .iter()
                    .any(|f| matches!(f, Flag::UnionMatch(_, _)));
                let has_first_match = v
                    .conditions()
                    .flags
                    .iter()
                    .any(|f| matches!(f, Flag::FirstMatch(_, _)));

                if !has_union_match && !has_first_match {
                    v.add_flag(if matches!(target, TyResolvedRef::Union(_)) {
                        Flag::UnionMatch(i, vec![])
                    } else {
                        Flag::FirstMatch(i, vec![])
                    });
                }
            }
            Ok(Some(v))
        }
        None => {
            if !res.is_empty() {
                let errors = res.iter().filter_map(|r| r.as_ref().err());
                Err(ctx.error_merge_multiple(
                    &format!("Failed to find any {} in {} items", target, res.len()),
                    errors,
                ))
            } else {
                Err(ctx.error_internal("Index out of bounds"))
            }
        }
    }
}
