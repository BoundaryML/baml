class PatternError {
    message: string,
}

rust class Pattern {
    rust function compile(expr: string) -> Pattern throws PatternError
    rust function is_match(self, text: string) -> bool
    rust function find_first(self, text: string) -> string | null
}

rust function parse_token(s: string) -> int | string | null

function main(expr: string = "^[a-z]+-[0-9]+$", text: string = "release-42") -> string {
    let pat = Pattern.compile(expr) catch (e) {
        PatternError => {
            return "invalid pattern: " + e.message;
        },
    };
    let matched = if (pat.is_match(text)) {
        "true"
    } else {
        "false"
    };
    let found = pat.find_first(text) ?? "<none>";
    "matched=" + matched + " found=" + found
}

test "pkg_regex matches and catches invalid patterns" {
    let pat = Pattern.compile("^[a-z]+-[0-9]+$") catch (e) {
        _ => {
            assert.is_true(false);
            return;
        },
    };
    assert.is_true(pat.is_match("abc-123"));
    assert.is_true(!pat.is_match("ABC-123"));
    assert.equal(pat.find_first("abc-123"), "abc-123");

    let saw_err = false;
    let _ = Pattern.compile("[unclosed") catch (e) {
        PatternError => {
            saw_err = true;
            pat
        },
    };
    assert.is_true(saw_err);

    assert.equal(parse_token("42"), 42);
    assert.equal(parse_token("hello"), "hello");
    assert.equal(parse_token(""), null);
}
