//! Fuzzy string matching for enum variants, string literals, booleans, and class field names.
//! Mirrors `bex_sap/src/deserializer/coercer/match_string.rs`.

/// (internal) One candidate for `_match_string`: canonical return name plus its valid match texts.
class _StringCandidate {
    name: string,
    values: string[],
}

/// (internal) Result of `_match_string`.
class _StringMatchResult {
    matched: string,
    score: int,
}

/// (internal) Keeps only Unicode alphanumeric characters, `-`, and `_`.
function _without_punctuation(s: string) -> string throws never {
    let chars = s.chars();
    let out: string[] = [];
    for (let ch in chars) {
        if (ch.is_alphanumeric() || ch == "-" || ch == "_") {
            out.push(ch);
        }
    }
    out.join("")
}

/// (internal) Heuristic field-key matcher (exact, unaccented, stripped-punctuation case-insensitive).
function _matches_string_to_string(raw_value: string, target: string) -> bool throws never {
    let value_str = raw_value.trim();
    if (target == value_str) {
        return true;
    }
    let unaccented_value = _remove_accents(value_str);
    let unaccented_target = _remove_accents(target);
    if (unaccented_target == unaccented_value) {
        return true;
    }
    let stripped_value = _without_punctuation(unaccented_value).to_lower_case();
    let stripped_target = _without_punctuation(unaccented_target).to_lower_case();
    stripped_value == stripped_target
}

/// (internal) Internal hit from `_string_match_strategy`.
class _StrategyMatch {
    matched: string,
    extra_score: int,
    ambiguous: string[]?,
}

/// (internal) One substring occurrence `(start, end, candidate_name)`.
class _SubMatch {
    start: int,
    end: int,
    variant: string,
}

/// (internal) Finds all non-overlapping-from-left indices where `needle` occurs in `haystack`.
/// Mirrors Rust `str::match_indices` (codepoint offsets).
function _match_indices(haystack: string, needle: string) -> int[] throws never {
    let out: int[] = [];
    let nlen = needle.length();
    if (nlen == 0) {
        let i = 0;
        let hlen = haystack.length();
        while (i <= hlen) {
            out.push(i);
            i += 1;
        }
        return out;
    }
    let pos = 0;
    let hlen = haystack.length();
    while (pos + nlen <= hlen) {
        let rest = haystack.slice(pos, hlen);
        match (rest.index_of(needle)) {
            null => {
                break;
            },
            let rel: int => {
                let abs = pos + rel;
                out.push(abs);
                pos = abs + nlen;
            },
        }
    }
    out
}

/// (internal) Case-sensitive heuristic strategy: exact -> unaccented -> substring.
function _string_match_strategy(
    value_str: string,
    candidates: _StringCandidate[],
    allow_substring_match: bool,
) -> _StrategyMatch? throws never {
    // Strategy 1: exact match, preferring earliest position in each candidate's value list
    // (rendered names come before descriptions), breaking ties by declaration order.
    let best_pos = -1;
    let best_name = "";
    for (let cand in candidates) {
        let pos = 0;
        while (pos < cand.values.length()) {
            if (cand.values[pos] == value_str) {
                if (best_pos == -1 || pos < best_pos) {
                    best_pos = pos;
                    best_name = cand.name;
                }
                break;
            }
            pos += 1;
        }
    }
    if (best_pos != -1) {
        return _StrategyMatch {
            matched: best_name,
            extra_score: 0,
            ambiguous: null,
        };
    }

    // Strategy 2: unaccented case-sensitive match. Collect all matches to detect ambiguity.
    let unaccented_value = _remove_accents(value_str);
    let unaccented_matches: string[] = [];
    for (let cand in candidates) {
        let hit = false;
        for (let v in cand.values) {
            if (_remove_accents(v) == unaccented_value) {
                hit = true;
                break;
            }
        }
        if (hit) {
            unaccented_matches.push(cand.name);
        }
    }
    if (unaccented_matches.length() == 1) {
        return _StrategyMatch {
            matched: unaccented_matches[0],
            extra_score: 0,
            ambiguous: null,
        };
    }
    if (unaccented_matches.length() > 1) {
        let amb: string[] = [];
        for (let m in unaccented_matches) {
            amb.push(`${m} (1 times)`);
        }
        return _StrategyMatch {
            matched: unaccented_matches[0],
            extra_score: unaccented_matches.length(),
            ambiguous: amb,
        };
    }

    if (!allow_substring_match) {
        return null;
    }

    // Strategy 3: substring matches (raw first, then unaccented fallback).
    let all_matches: _SubMatch[] = [];
    for (let cand in candidates) {
        for (let valid_name in cand.values) {
            if (valid_name.is_empty()) {
                continue;
            }
            let nlen = valid_name.length();
            for (let start in _match_indices(value_str, valid_name)) {
                all_matches.push(_SubMatch {
                    start: start,
                    end: start + nlen,
                    variant: cand.name,
                });
            }
        }
    }

    if (all_matches.is_empty()) {
        for (let cand in candidates) {
            for (let valid_name in cand.values) {
                let uv = _remove_accents(valid_name);
                if (uv.is_empty()) {
                    continue;
                }
                let ulen = uv.length();
                for (let start in _match_indices(unaccented_value, uv)) {
                    all_matches.push(_SubMatch {
                        start: start,
                        end: start + ulen,
                        variant: cand.name,
                    });
                }
            }
        }
    }

    if (all_matches.is_empty()) {
        return null;
    }

    // Sort by start ascending, then end descending (longer match first).
    all_matches.sort_by((a: _SubMatch, b: _SubMatch) -> baml.ops.Ordering throws never {
        if (a.start < b.start) {
            return baml.ops.Ordering.Less;
        }
        if (a.start > b.start) {
            return baml.ops.Ordering.Greater;
        }
        if (a.end > b.end) {
            return baml.ops.Ordering.Less;
        }
        if (a.end < b.end) {
            return baml.ops.Ordering.Greater;
        }
        baml.ops.Ordering.Equal
    });

    // Greedy non-overlapping filter.
    let variant_counts: map<string, int> = {};
    let last_end = 0;
    for (let m in all_matches) {
        if (m.start >= last_end) {
            last_end = m.end;
            let prev = variant_counts.get(m.variant) ?? 0;
            let _ = variant_counts.set(m.variant, prev + 1);
        }
    }

    let best_variant = "";
    let max_count = 0;
    for (let (let k, let c) in variant_counts.entries()) {
        if (c > max_count) {
            max_count = c;
            best_variant = k;
        }
    }
    if (max_count == 0) {
        return null;
    }

    let ties: string[] = [];
    for (let (let k, let c) in variant_counts.entries()) {
        if (c == max_count) {
            ties.push(`${k} (${c} times)`);
        }
    }
    let amb: string[]? = if (ties.length() > 1) { ties } else { null };
    let score = 2 + if (ties.length() > 1) { ties.length() * max_count } else { 0 };
    _StrategyMatch {
        matched: best_variant,
        extra_score: score,
        ambiguous: amb,
    }
}

/// (internal) Full heuristic string matcher (raw -> without punctuation -> lowercase without punctuation).
function _match_string(
    ctx: _ParsingContext,
    target_name: string,
    value: _JsonishValue,
    candidates: _StringCandidate[],
    allow_substring_match: bool,
) -> _StringMatchResult throws _ParsingError {
    match (value.kind) {
        _JsonishKind.Null => {
            throw ctx.error_unexpected_null(target_name);
        },
        _ => {},
    };

    let base_score = 0;
    let match_context = match (value.kind) {
        _JsonishKind.String => value.text.trim(),
        _JsonishKind.AnyOf => {
            base_score += 2; // ObjectToString
            value.text.trim()
        },
        _ => {
            base_score += 2; // ObjectToString
            _jsonish_display(value).trim()
        },
    };

    // Attempt 1: case-sensitive with punctuation.
    if let hit: _StrategyMatch = _string_match_strategy(
        match_context,
        candidates,
        allow_substring_match,
    ) {
        return _finish_string_match(ctx, target_name, hit, base_score);
    }

    // Attempt 2: case-sensitive without punctuation.
    let stripped_context = _without_punctuation(match_context);
    let stripped_candidates: _StringCandidate[] = [];
    for (let cand in candidates) {
        let vals: string[] = [];
        for (let v in cand.values) {
            vals.push(_without_punctuation(v));
        }
        stripped_candidates.push(_StringCandidate {
            name: cand.name,
            values: vals,
        });
    }
    if let hit: _StrategyMatch = _string_match_strategy(
        stripped_context,
        stripped_candidates,
        allow_substring_match,
    ) {
        return _finish_string_match(ctx, target_name, hit, base_score);
    }

    // Attempt 3: case-insensitive without punctuation.
    let lower_context = stripped_context.to_lower_case();
    let lower_candidates: _StringCandidate[] = [];
    for (let cand in stripped_candidates) {
        let vals: string[] = [];
        for (let v in cand.values) {
            vals.push(v.to_lower_case());
        }
        lower_candidates.push(_StringCandidate {
            name: cand.name,
            values: vals,
        });
    }
    if let hit: _StrategyMatch = _string_match_strategy(
        lower_context,
        lower_candidates,
        allow_substring_match,
    ) {
        return _finish_string_match(ctx, target_name, hit, base_score);
    }

    throw ctx.error_unexpected_type(target_name, _jsonish_debug(value));
}

function _finish_string_match(
    ctx: _ParsingContext,
    target_name: string,
    hit: _StrategyMatch,
    base_score: int,
) -> _StringMatchResult throws _ParsingError {
    if let amb: string[] = hit.ambiguous {
        throw ctx.error_too_many_matches(target_name, amb);
    }
    _StringMatchResult {
        matched: hit.matched,
        score: base_score + hit.extra_score,
    }
}
