// Prose is never syntax: `client`, `prompt` and `tools` inside a string literal
// are text, in both quoting forms, and ordinary names outside one.
//
// They once opened the body of a removed kind of function, and a body that
// merely mentioned one in a string was misread as that kind.
//
// Entry functions have unique prefixes: all baml_src files compile to the same
// `user` package.

// ---- bare literal as the whole body (the original repro shapes) ----

function clsstr_quoted_client() -> string {
    "the client sent nothing"
}

function clsstr_quoted_prompt() -> string {
    "the prompt was empty"
}

function clsstr_quoted_tools() -> string {
    "the tools list"
}

function clsstr_quoted_bare_word() -> string {
    "client"
}

function clsstr_backtick_client() -> string {
    `the client sent nothing`
}

function clsstr_backtick_interpolated() -> string {
    `prompt: ${"client"} and tools`
}

// An escaped quote must not end the literal early, leaving `client` exposed.
function clsstr_escaped_quotes() -> string {
    "say \"client\" now"
}

// An unbalanced brace inside a literal must not desynchronize the scan's
// brace-depth tracking.
function clsstr_unbalanced_brace() -> string {
    "a { client and a prompt"
}

// ---- let-bound literals (the documented workaround shape stays valid) ----

function clsstr_let_bound() -> string {
    let msg = "the client sent nothing";
    let tmpl = `the prompt was empty`;
    `${msg}/${tmpl}`
}

// ---- shapes that were already safe, kept safe ----

function clsstr_plural() -> string {
    "clients here"
}

function clsstr_trailing_dot() -> string {
    "a client."
}

function clsstr_assignment_text() -> string {
    "client = x"
}

// A real identifier named `client` still parses as an expression, not a field.
function clsstr_client_param(client: string) -> string {
    client.to_upper_case()
}

test "clsstr_string_contents_do_not_make_an_llm_function" {
    assert.equal(clsstr_quoted_client(), "the client sent nothing");
    assert.equal(clsstr_quoted_prompt(), "the prompt was empty");
    assert.equal(clsstr_quoted_tools(), "the tools list");
    assert.equal(clsstr_quoted_bare_word(), "client");
    assert.equal(clsstr_backtick_client(), "the client sent nothing");
    assert.equal(clsstr_backtick_interpolated(), "prompt: client and tools");
    assert.equal(clsstr_escaped_quotes(), "say \"client\" now");
    assert.equal(clsstr_unbalanced_brace(), "a { client and a prompt")
}

test "clsstr_previously_safe_shapes_stay_safe" {
    assert.equal(clsstr_let_bound(), "the client sent nothing/the prompt was empty");
    assert.equal(clsstr_plural(), "clients here");
    assert.equal(clsstr_trailing_dot(), "a client.");
    assert.equal(clsstr_assignment_text(), "client = x");
    assert.equal(clsstr_client_param("ok"), "OK")
}
