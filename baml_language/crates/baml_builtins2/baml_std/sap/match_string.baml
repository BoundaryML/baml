class _StringCandidate {
    name: string,
    values: string[],
}

class _StringMatchResult {
    matched: string,
    score: int,
}

function _without_punctuation(s: string) -> string throws never {
    own chars = s.chars();
    own out: string[] = [];
    for (borrow ch in chars) {
        if (ch.is_alphanumeric() || ch == "-" || ch == "_") {
            out.push(ch);
        }
    }
    out.join("")
}

function _matches_string_to_string(raw_value: string, target: string) -> bool throws never {
    own value_str = raw_value.trim();
    if (target == value_str) {
        return true;
    }
    own unaccented_value = _remove_accents(value_str);
    own unaccented_target = _remove_accents(target);
    if (unaccented_target == unaccented_value) {
        return true;
    }
    own stripped_value = _without_punctuation(unaccented_value).to_lower_case();
    own stripped_target = _without_punctuation(unaccented_target).to_lower_case();
    stripped_value == stripped_target
}

class _StrategyMatch {
    matched: string,
    extra_score: int,
    ambiguous: string[]?,
}

class _SubMatch {
    start: int,
    end: int,
    variant: string,
}

function _match_indices(haystack: string, needle: string) -> int[] throws never {
    own out: int[] = [];
    own nlen = needle.length();
    if (nlen == 0) {
        own i = 0;
        own hlen = haystack.length();
        while (i <= hlen) {
            out.push(i);
            i += 1;
        }
        return out;
    }
    own parts = haystack.split(needle);
    own pos = 0;
    own i = 0;
    while (i + 1 < parts.length()) {
        pos += parts[i].length();
        out.push(pos);
        pos += nlen;
        i += 1;
    }
    out
}

function _string_match_strategy(
    value_str: string,
    candidates: _StringCandidate[],
    allow_substring_match: bool,
) -> _StrategyMatch? throws never {
    own best_pos = -1;
    own best_name = "";
    for (borrow cand in candidates) {
        own pos = 0;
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

    own unaccented_value = _remove_accents(value_str);
    own unaccented_matches: string[] = [];
    for (borrow cand in candidates) {
        own hit = false;
        for (borrow v in cand.values) {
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
        own amb: string[] = [];
        for (borrow m in unaccented_matches) {
            amb.push(`${m} (1 times)`);
        }
        return _StrategyMatch {
            matched: unaccented_matches[0],
            extra_score: unaccented_matches.length(),
            ambiguous: own amb,
        };
    }

    if (!allow_substring_match) {
        return null;
    }

    own all_matches: _SubMatch[] = [];
    for (borrow cand in candidates) {
        for (borrow valid_name in cand.values) {
            if (valid_name.is_empty()) {
                continue;
            }
            own nlen = valid_name.length();
            for (own start in _match_indices(value_str, valid_name)) {
                all_matches.push(_SubMatch {
                    start: start,
                    end: start + nlen,
                    variant: cand.name,
                });
            }
        }
    }

    if (all_matches.is_empty()) {
        for (borrow cand in candidates) {
            for (borrow valid_name in cand.values) {
                own uv = _remove_accents(valid_name);
                if (uv.is_empty()) {
                    continue;
                }
                own ulen = uv.length();
                for (own start in _match_indices(unaccented_value, uv)) {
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

    all_matches.sort_by(
        (a: _SubMatch, b: _SubMatch) -> baml.ops.Ordering throws never {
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
        },
    );

    own variant_counts: map<string, int> = {};
    own last_end = 0;
    for (borrow m in all_matches) {
        if (m.start >= last_end) {
            last_end = m.end;
            own prev = variant_counts.get(m.variant) ?? 0;
            own _ = variant_counts.set(m.variant, prev + 1);
        }
    }

    own best_variant = "";
    own max_count = 0;
    for (own (k, c) in variant_counts.entries()) {
        if (c > max_count) {
            max_count = c;
            best_variant = k;
        }
    }
    if (max_count == 0) {
        return null;
    }

    own ties: string[] = [];
    for (own (k, c) in variant_counts.entries()) {
        if (c == max_count) {
            ties.push(`${k} (${c} times)`);
        }
    }
    own tie_count = ties.length();
    own amb: string[]? = if (tie_count > 1) { ties } else { null };
    own score = 2 + if (tie_count > 1) {
        tie_count * max_count
    } else {
        0
    };
    _StrategyMatch {
        matched: best_variant,
        extra_score: score,
        ambiguous: own amb,
    }
}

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

    own base_score = 0;
    own match_context = match (value.kind) {
        _JsonishKind.String => value.text.trim(),
        _JsonishKind.AnyOf => {
            base_score += 2;
            value.text.trim()
        },
        _ => {
            base_score += 2;
            _jsonish_display(value).trim()
        },
    };

    if (borrow hit: _StrategyMatch = _string_match_strategy(
        match_context,
        candidates,
        allow_substring_match,
    )) {
        return _finish_string_match(ctx, target_name, hit, base_score);
    }

    own stripped_context = _without_punctuation(match_context);
    own stripped_candidates: _StringCandidate[] = [];
    for (borrow cand in candidates) {
        own vals: string[] = [];
        for (borrow v in cand.values) {
            vals.push(_without_punctuation(v));
        }
        stripped_candidates.push(_StringCandidate {
            name: cand.name,
            values: own vals,
        });
    }
    if (borrow hit: _StrategyMatch = _string_match_strategy(
        stripped_context,
        stripped_candidates,
        allow_substring_match,
    )) {
        return _finish_string_match(ctx, target_name, hit, base_score);
    }

    own lower_context = stripped_context.to_lower_case();
    own lower_candidates: _StringCandidate[] = [];
    for (borrow cand in stripped_candidates) {
        own vals: string[] = [];
        for (borrow v in cand.values) {
            vals.push(v.to_lower_case());
        }
        lower_candidates.push(_StringCandidate {
            name: cand.name,
            values: own vals,
        });
    }
    if (borrow hit: _StrategyMatch = _string_match_strategy(
        lower_context,
        lower_candidates,
        allow_substring_match,
    )) {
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
    if (borrow amb: string[] = hit.ambiguous) {
        throw ctx.error_too_many_matches(target_name, amb);
    }
    _StringMatchResult {
        matched: hit.matched,
        score: base_score + hit.extra_score,
    }
}
