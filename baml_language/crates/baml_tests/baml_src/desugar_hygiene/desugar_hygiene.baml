// Syntax that lowers to calls into the standard library — `spawn { .. }`,
// `env.X`, a `prompt` template — names the library's packages by IDENTITY. A binding in scope that happens to be called
// `baml`, `ai` or `openai`, or a namespace of this package called `ai` (see
// `ai/` and `baml/` beside this file), is ordinary: it does not capture
// the lowered code, and the lowered code does not stop it from being used.
//
// Compiler side: every path a desugar in crates/baml_compiler2_ast writes to
// name a standard-library declaration is marked compiler-written
// (`PathOrigin::Compiler`), and HIR reads its first segment as the language
// package by identity (`PathHead::Lang`), never as a name of the scope it
// lands in.
//
// Corpus convention: every case body is a top-level `function`, `test` blocks
// only assert.

// ─── every way a body binds a name ───────────────────────────────────────────

function hygiene_local() -> int {
    own baml = 5;
    scope {
        own task = spawn { baml + 1 };
        await task
    }
}

function hygiene_parameter(baml: int) -> int {
    scope {
        own task = spawn { baml + 1 };
        await task
    }
}

function hygiene_lambda_parameter() -> int {
    own run = (baml: int) -> int {
        scope {
            own task = spawn { baml + 1 };
            await task
        }
    };
    run(5)
}

class HygieneBox { baml: int }

function hygiene_destructured(box: HygieneBox) -> int {
    borrow HygieneBox { baml } = box;
    scope {
        own task = spawn { baml + 1 };
        await task
    }
}

function hygiene_for_in(xs: int[]) -> int {
    own total = 0;
    for (borrow baml in xs) {
        scope {
            own task = spawn { baml + 1 };
            total += await task;
        }
    }
    total
}

function hygiene_static_type_binding() -> int {
    let type baml = int.type();
    scope {
        own task = spawn { 6 };
        await task
    }
}

function hygiene_runtime_type_binding(t: reflect.Type) -> int {
    let type baml = t;
    scope {
        own task = spawn { 6 };
        await task
    }
}

// `env.X` under a binding named `baml`: still the late-bound reference.
function hygiene_env(baml: string) -> string {
    env.BAML_TEST_HYGIENE_VAR.name + baml
}

// A bare `prompt` template tag under a binding named `ai`.
function hygiene_prompt_tag() -> int {
    own ai = 1;
    own rendered = prompt`hello ${ai}`;
    ai
}

// ─── items, generics and catch bindings named like packages ──────────────────

// An ITEM of this namespace named `baml` is as ordinary as a binding: the
// lowered `spawn` names the language package by identity. (A WRITTEN
// `baml.x` in this namespace would read the class — an own item shadows a
// package entirely, see `reflect_shadowing`.)
class baml { label: string }

function hygiene_item_named_baml() -> int {
    own b = baml { label: "xyz" };
    scope {
        own task = spawn { b.label.length() };
        await task
    }
}

// Generic parameters named like the packages a body's lowering uses.
function hygiene_generics<ai, baml>(x: ai, y: baml) -> int {
    scope {
        own task = spawn { 2 };
        await task
    }
}

// A catch binding named `baml`.
function hygiene_catch_binding() -> int {
    own caught = { throw "x" } catch (baml) { _ => 3 };
    scope {
        own task = spawn { caught };
        await task
    }
}

// `#4543`: `reflect` is a package a local shadows like any other.
function hygiene_reflect_local() -> int {
    own reflect = 1;
    reflect + 1
}

// `${x}` lowers to `baml.String.from(x)`, the primitive's companion by
// identity: a parameter named `string` does not capture it.
function hygiene_string_binding(string: int) -> string {
    `value: ${string}`
}

// `$init_test` binds its collector under a name no body can spell, so a
// user function named `registry` is callable from a test (see the test
// block below).
function registry() -> int {
    4
}

// ─── this package's own namespaces ───────────────────────────────────────────

// This package's own namespaces named `ai` and `baml` (`ai/shadow.baml`,
// `baml/shadow.baml`, nested under this one) are reached as every
// namespace is, by their full `root.` path; a written `ai.Client` is the
// standard library's. Neither reading disturbs the other.
function hygiene_own_namespace() -> int {
    root.desugar_hygiene.ai.Client { marker: 7 }.marker
        + root.desugar_hygiene.baml.TaggedString { marker: 1 }.marker
}

// A ROOT-level namespace of this package named like a standard library
// package (`openai/` directly in the corpus) is reached as `root.openai.…`
// and captures nothing either.
function hygiene_root_namespace() -> int {
    root.openai.Client { marker: 9 }.marker
}

test "a binding named like a package does not capture lowered syntax" {
    assert.equal(hygiene_local(), 6);
    assert.equal(hygiene_parameter(5), 6);
    assert.equal(hygiene_lambda_parameter(), 6);
    assert.equal(hygiene_destructured(HygieneBox { baml: 5 }), 6);
    assert.equal(hygiene_for_in([1, 2]), 5);
    assert.equal(hygiene_static_type_binding(), 6);
    assert.equal(hygiene_runtime_type_binding(string.type()), 6);
    assert.equal(hygiene_env("!"), "BAML_TEST_HYGIENE_VAR!");
    assert.equal(hygiene_prompt_tag(), 1)
}

test "items, generics and catch bindings named like a package do not capture lowered syntax" {
    assert.equal(hygiene_item_named_baml(), 3);
    assert.equal(hygiene_generics<int, int>(1, 2), 2);
    assert.equal(hygiene_catch_binding(), 3);
    assert.equal(hygiene_reflect_local(), 2);
    assert.equal(hygiene_string_binding(7), "value: 7");
    assert.equal(registry(), 4)
}

test "a namespace named like a package does not capture lowered syntax" {
    assert.equal(hygiene_own_namespace(), 8);
    assert.equal(hygiene_root_namespace(), 9)
}
