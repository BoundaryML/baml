use std::{borrow::Cow, cmp::Ordering, collections::HashMap};

use super::ParsingContext;
use crate::{
    deserializer::{
        coercer::ParsingError,
        deserialize_flags::{DeserializerConditions, Flag},
        types::{DeserializerMeta, ValueWithFlags},
    },
    jsonish,
    sap_model::{TyResolvedRef, TypeIdent},
};

pub(super) fn matches_string_to_string<N: TypeIdent>(
    _parsing_context: &ParsingContext<'_, '_, '_, N>,
    raw_value: &str,
    target: &str,
) -> bool {
    let value_str = raw_value.trim();

    if target == value_str {
        return true;
    }
    let unaccented_value_str = remove_accents(value_str);
    let unaccented_target = remove_accents(target);
    if unaccented_target == unaccented_value_str {
        return true;
    }

    let stripped_value: String = without_punctuation(&unaccented_value_str)
        .flat_map(char::to_lowercase)
        .collect();
    let stripped_target: String = without_punctuation(&unaccented_target)
        .flat_map(char::to_lowercase)
        .collect();
    stripped_value == stripped_target
}

#[allow(clippy::needless_pass_by_value)]
pub(super) fn match_string<'s, 'v, 't, N: TypeIdent>(
    ctx: &ParsingContext<'s, 'v, 't, N>,
    target: TyResolvedRef<'t, N>,
    value: Cow<'v, jsonish::Value<'s>>,
    candidates: &[(&'t str, Vec<impl AsRef<str>>)],
    allow_substring_match: bool,
) -> Result<ValueWithFlags<'s, 'v, 't, &'t str, N>, ParsingError>
where
    's: 'v,
{
    if matches!(*value, jsonish::Value::Null) {
        return Err(ctx.error_unexpected_null(&target));
    }

    let mut flags = DeserializerConditions::new();

    let match_context: Cow<'_, str> = match &*value {
        jsonish::Value::String(s, _) => Cow::Borrowed(s.trim()),
        jsonish::Value::AnyOf(_, s) => {
            flags.add_flag(Flag::ObjectToString(value.clone()));
            Cow::Borrowed(s.trim())
        }
        _ => {
            flags.add_flag(Flag::ObjectToString(value.clone()));
            Cow::Owned(format!("{value}").trim().to_string())
        }
    };

    if let Some(string_match) = string_match_strategy(
        match_context.as_ref(),
        candidates,
        &mut flags,
        allow_substring_match,
    ) {
        return try_match_only_once(ctx, target, string_match, flags);
    }

    let match_context: String = without_punctuation(match_context.as_ref()).collect();

    let mut candidates: Vec<_> = candidates
        .iter()
        .map(|(candidate, valid_values)| {
            let stripped_valid_values = valid_values
                .iter()
                .map(|v| without_punctuation(v.as_ref()).collect::<String>())
                .collect();
            (*candidate, stripped_valid_values)
        })
        .collect();

    if let Some(string_match) = string_match_strategy(
        &match_context,
        &candidates,
        &mut flags,
        allow_substring_match,
    ) {
        return try_match_only_once(ctx, target, string_match, flags);
    }

    let match_context = match_context.to_lowercase();

    for (_, valid_values) in &mut candidates {
        for v in valid_values.iter_mut() {
            *v = v.to_lowercase();
        }
    }

    if let Some(string_match) = string_match_strategy(
        &match_context,
        &candidates,
        &mut flags,
        allow_substring_match,
    ) {
        return try_match_only_once(ctx, target, string_match, flags);
    }

    Err(ctx.error_unexpected_type(&target, &value))
}

fn without_punctuation(s: &str) -> impl Iterator<Item = char> + '_ {
    s.chars()
        .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
}

fn remove_accents(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;

    let s = s
        .replace('ß', "ss")
        .replace('æ', "ae")
        .replace('Æ', "AE")
        .replace('ø', "o")
        .replace('Ø', "O")
        .replace('œ', "oe")
        .replace('Œ', "OE");

    s.nfkd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .collect()
}

fn try_match_only_once<'s, 'v, 't, 'c, N: TypeIdent>(
    parsing_context: &ParsingContext<'s, 'v, 't, N>,
    target: TyResolvedRef<'t, N>,
    string_match: &'c str,
    flags: DeserializerConditions<'s, 'v, 't, N>,
) -> Result<ValueWithFlags<'s, 'v, 't, &'c str, N>, ParsingError>
where
    's: 'v,
{
    if let Some(mismatch) = flags.flags.iter().find_map(|f| match f {
        Flag::StrMatchOneFromMany(options) => Some(options),
        _ => None,
    }) {
        return Err(parsing_context.error_too_many_matches(
            &target,
            mismatch
                .iter()
                .map(|(string, count)| format!("{string} ({count} times)")),
        ));
    }

    Ok(ValueWithFlags::new(
        string_match,
        DeserializerMeta { flags, ty: target },
    ))
}

fn string_match_strategy<'t, N: TypeIdent>(
    value_str: &str,
    candidates: &[(&'t str, Vec<impl AsRef<str>>)],
    flags: &mut DeserializerConditions<'_, '_, 't, N>,
    allow_substring_match: bool,
) -> Option<&'t str> {
    let exact_match = candidates
        .iter()
        .filter_map(|(candidate, valid_values)| {
            valid_values
                .iter()
                .position(|v| v.as_ref() == value_str)
                .map(|position| (position, *candidate))
        })
        .min_by_key(|(position, _)| *position);
    if let Some((_, candidate)) = exact_match {
        return Some(candidate);
    }

    let unaccented_value_str = remove_accents(value_str);
    let unaccented_matches: Vec<&'t str> = candidates
        .iter()
        .filter(|(_, valid_values)| {
            valid_values
                .iter()
                .any(|v| remove_accents(v.as_ref()) == unaccented_value_str)
        })
        .map(|(candidate, _)| *candidate)
        .collect();

    if unaccented_matches.len() == 1 {
        return Some(unaccented_matches[0]);
    } else if unaccented_matches.len() > 1 {
        flags.add_flag(Flag::StrMatchOneFromMany(
            unaccented_matches
                .iter()
                .map(|c| (Cow::Borrowed(*c), 1))
                .collect(),
        ));
        return Some(unaccented_matches[0]);
    }

    if !allow_substring_match {
        return None;
    }

    let mut all_matches: Vec<(usize, usize, &str, &'t str)> = Vec::new();

    for (variant, valid_names) in candidates {
        for valid_name in valid_names {
            for (start_idx, _) in value_str.match_indices(valid_name.as_ref()) {
                let end_idx = start_idx + valid_name.as_ref().len();
                all_matches.push((start_idx, end_idx, valid_name.as_ref(), variant));
            }
        }
    }

    if all_matches.is_empty() {
        for (variant, valid_names) in candidates {
            for valid_name in valid_names {
                let unaccented_valid_name = remove_accents(valid_name.as_ref());
                for (start_idx, _) in unaccented_value_str.match_indices(&unaccented_valid_name) {
                    let end_idx = start_idx + unaccented_valid_name.len();
                    all_matches.push((start_idx, end_idx, valid_name.as_ref(), variant));
                }
            }
        }
    }

    if all_matches.is_empty() {
        return None;
    }

    all_matches.sort_by(|a, b| {
        match a.0.cmp(&b.0) {
            Ordering::Equal => b.1.cmp(&a.1),
            ordering => ordering,
        }
    });

    let mut filtered_matches = Vec::new();
    let mut last_end = 0;

    for current_match in all_matches {
        if current_match.0 >= last_end {
            last_end = current_match.1;
            filtered_matches.push(current_match);
        }
    }

    let mut variant_counts = HashMap::<&'t str, usize>::new();
    for (_, _, _, variant) in &filtered_matches {
        if let Some(count) = variant_counts.get_mut(*variant) {
            *count += 1;
        } else {
            variant_counts.insert(variant, 1);
        }
    }

    if let Some((best_match, max_count)) = variant_counts.iter().max_by_key(|(_, c)| **c) {
        flags.add_flag(Flag::SubstringMatch(Cow::Owned(value_str.to_string())));

        let ties: Vec<_> = variant_counts
            .iter()
            .filter(|(_, count)| *count == max_count)
            .map(|(variant, count)| (Cow::Borrowed(*variant), *count))
            .collect();

        if ties.len() > 1 {
            flags.add_flag(Flag::StrMatchOneFromMany(ties));
        }

        return Some(best_match);
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_remove_accents_etude() {
        assert_eq!(remove_accents("étude"), "etude");
    }

    #[test]
    fn test_remove_accents_francais() {
        assert_eq!(remove_accents("français"), "francais");
    }

    #[test]
    fn test_remove_accents_espanol() {
        assert_eq!(remove_accents("Español"), "Espanol");
    }

    #[test]
    fn test_remove_accents_portugues() {
        assert_eq!(remove_accents("português"), "portugues");
    }

    #[test]
    fn test_remove_accents_medium() {
        assert_eq!(remove_accents("médium"), "medium");
    }

    #[test]
    fn test_remove_accents_grun() {
        assert_eq!(remove_accents("Grün"), "Grun");
    }

    #[test]
    fn test_remove_accents_uber() {
        assert_eq!(remove_accents("Über"), "Uber");
    }

    #[test]
    fn test_remove_accents_strasse() {
        assert_eq!(remove_accents("Straße"), "Strasse");
    }

    #[test]
    fn test_remove_accents_stadt() {
        assert_eq!(remove_accents("Stadt"), "Stadt");
    }

    #[test]
    fn test_remove_accents_ae_ligature() {
        assert_eq!(remove_accents("æ"), "ae");
        assert_eq!(remove_accents("Æ"), "AE");
    }

    #[test]
    fn test_remove_accents_o_ligature() {
        assert_eq!(remove_accents("ø"), "o");
        assert_eq!(remove_accents("Ø"), "O");
    }

    #[test]
    fn test_remove_accents_oe_ligature() {
        assert_eq!(remove_accents("œ"), "oe");
        assert_eq!(remove_accents("Œ"), "OE");
    }

    #[test]
    fn test_remove_accents_danish_word() {
        assert_eq!(remove_accents("København"), "Kobenhavn");
    }

    #[test]
    fn test_remove_accents_french_word() {
        assert_eq!(remove_accents("cœur"), "coeur");
        assert_eq!(remove_accents("œuvre"), "oeuvre");
    }

    #[test]
    fn test_remove_accents_mixed_ligatures() {
        assert_eq!(
            remove_accents("Straße ældre øl œuvre"),
            "Strasse aeldre ol oeuvre"
        );
    }

    #[test]
    fn test_remove_accents_non_alphanumeric() {
        assert_eq!(
            remove_accents("ß, æ, ø, œ, こんにちは, 🦄"),
            "ss, ae, o, oe, こんにちは, 🦄"
        );
    }
}
