// Or-patterns of enum variants with a guard, on an optional scrutinee, and
// `is` against an enum variant through `unknown`.

enum Tok {
    A
    B
    C
    RParen
    Comma
}

function evp_classify(t: Tok?, flag: bool) -> string throws never {
    match (t) {
        Tok.A | Tok.B | Tok.C if !flag => "MATCHED_ABC"
        Tok.RParen => "RPAREN"
        _ => "OTHER"
    }
}

function evp_check_variant(x: unknown) -> string throws never {
    let is_a = x is Tok.A;
    let is_rp = x is Tok.RParen;
    let is_tok = x is Tok;
    `${is_a},${is_rp},${is_tok}`
}

test "or_pattern_with_guard_matches_when_the_guard_holds" {
    assert.equal(evp_classify(Tok.A, false), "MATCHED_ABC");
    assert.equal(evp_classify(Tok.B, false), "MATCHED_ABC")
}

test "or_pattern_with_failing_guard_falls_through" {
    assert.equal(evp_classify(Tok.B, true), "OTHER")
}

test "other_variants_and_null_skip_the_or_pattern" {
    assert.equal(evp_classify(Tok.RParen, false), "RPAREN");
    assert.equal(evp_classify(Tok.Comma, false), "OTHER");
    assert.equal(evp_classify(null, false), "OTHER")
}

test "is_enum_variant_on_unknown" {
    assert.equal(evp_check_variant(Tok.A), "true,false,true");
    assert.equal(evp_check_variant(Tok.RParen), "false,true,true");
    assert.equal(evp_check_variant(Tok.Comma), "false,false,true");
    assert.equal(evp_check_variant("not a token"), "false,false,false")
}
