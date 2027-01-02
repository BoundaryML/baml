// `env.X` desugars to a LATE-BOUND reference: `baml.env.ref("X")`.
//
// It used to desugar to `baml.env.get_or_panic("X")` — an eager read. That was
// wrong in two ways:
//
//   1. `const Foo = ...` declarations are evaluated during `$init`, which
//      cannot perform io. An eager env read there died at runtime with an
//      opaque `InitFailed`. The `const EnvRefDesugarClient = ...` declaration
//      below is that exact repro; today it is a passing test.
//   2. Hosts routinely load secrets *after* the runtime initializes, so a
//      snapshot taken at declaration time is stale.
//
// The `Ref` carries the variable NAME only — a secret is never captured into a
// constructed value. Reads happen at use time via `.get()` / `.get_or_panic()`
// / `.or(fallback)`.
//
// Compiler side: crates/baml_compiler2_ast/src/lower_expr_body.rs
// (`lower_env_access_expr`). Stdlib side: baml_std/baml/env/env.baml.
//
// Corpus convention: every case body is a top-level `function`, `test` blocks
// only assert (test-block locals are boxed by the VM).

// ─── the reference is pure data ──────────────────────────────────────────────

// The declared return type is the static-type assertion: `env.X` must be a
// `baml.env.Ref`, not a string. If the desugar regressed to `get_or_panic`,
// this would fail to compile with a string-vs-Ref mismatch.
function EnvRefOf() -> baml.env.Ref {
    own r = env.BAML_TEST_ENV_REF_SOME_VAR;
    r
}

// The reference carries the NAME, never a value — reading it is io-free, so
// this works whether or not the variable is set.
function EnvRefName() -> string {
    own r = env.BAML_TEST_ENV_REF_SOME_VAR;
    r.name
}

// ─── reading through the reference ───────────────────────────────────────────

// `.get()` on an unset variable is null (no panic) — the difference from the
// old eager desugar, which threw `baml.panics.UserPanic` on the `env.X` itself.
function EnvRefUnsetGet() -> string? {
    own r = env.BAML_TEST_ENV_REF_UNSET;
    r.get()
}

// `.or(fallback)` yields the fallback for an unset variable.
function EnvRefUnsetOr() -> string {
    own r = env.BAML_TEST_ENV_REF_UNSET;
    r.or("fallback-value")
}

// The `??` chain over `.get()` — the shape hosts write by hand.
function EnvRefGetChain() -> string {
    env.BAML_TEST_ENV_REF_UNSET.get() ?? "chained-fallback"
}

// A reference built by name is the same thing the sugar produces.
function EnvRefExplicit() -> string {
    own r = baml.env.ref("BAML_TEST_ENV_REF_UNSET");
    r.or("explicit-fallback")
}

// ─── the `$init` repro: a global initializer reading env ─────────────────────

// THIS DECLARATION IS THE TEST. It is evaluated during `$init`, which cannot
// do io. With the old eager desugar the `env.X` read here aborted startup with
// `InitFailed`; with the late-bound `Ref` the field just holds the name, and
// the credential is read when a request is built.
global EnvRefDesugarClient = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = env.BAML_TEST_ENV_REF_UNSET,
    base_url = "http://localhost:1234",
);

// Reaching the client value at all proves `$init` completed. (Member access
// straight off a global binding does not resolve today —
// `EnvRefDesugarClient.requested_model()` reports `unresolved name: requested_model` — so bind it to an
// `ai.Client` local first and dispatch through the interface.)
function EnvRefClientId() -> string {
    borrow c: ai.Client = EnvRefDesugarClient;
    c.requested_model()
}

// A spec whose default client is the env-reading client. Never called — the
// point is that declaring it compiles and initializes.
function EnvRefDesugarFn_spec() -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "EnvRefDesugarFn",
        target_function: EnvRefDesugarFn,
        args: {},
        default_client: openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = env.BAML_TEST_ENV_REF_UNSET,
            base_url = "http://localhost:1234",
        ),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`hi`,
    }
}

function EnvRefDesugarFn(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    EnvRefDesugarFn_spec().call(client = own client, on_event = own on_event)
}

// The client expression is resolved when the FUNCTION is called (when it builds
// its spec), not at `$init` — reading it back exercises that path.
function EnvRefDesugarFnClientId() -> string {
    EnvRefDesugarFn_spec().default_client.requested_model()
}

// ─── dynamic client selection ────────────────────────────────────────────────

// A runtime `"provider/model"` string as the default client: not a literal, so
// `ai.clients.resolve` maps it to a client.
function EnvRefDynSelector() -> string {
    "openai/gpt-4o-mini"
}

function EnvRefDynClientFn_spec() -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "EnvRefDynClientFn",
        target_function: EnvRefDynClientFn,
        args: {},
        default_client: ai.clients.resolve(EnvRefDynSelector()),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`hi`,
    }
}

function EnvRefDynClientFn(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    EnvRefDynClientFn_spec().call(client = own client, on_event = own on_event)
}

function EnvRefDynClientId() -> string {
    EnvRefDynClientFn_spec().default_client.requested_model()
}

// ─── evaluation timing: call time, not `$init` ───────────────────────────────

// A selector with a prefix `ai.clients.resolve` does not know. Resolution
// throws — which makes this file a decisive timing probe.
function EnvRefBadSelector() -> string {
    "no-such-provider/some-model"
}

function EnvRefBadClientFn_spec() -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "EnvRefBadClientFn",
        target_function: EnvRefBadClientFn,
        args: {},
        default_client: ai.clients.resolve(EnvRefBadSelector()),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`hi`,
    }
}

function EnvRefBadClientFn(own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    EnvRefBadClientFn_spec().call(client = own client, on_event = own on_event)
}

// THE TIMING PROOF. The client expression lives in the function that builds the
// spec, so it runs when that function is CALLED, not during `$init`.
// If it ran at `$init`, the throw above would abort this namespace's
// initialization and take every other test in this file down with it. Instead
// nothing happens until `EnvRefBadClientFn_spec()` is called here.
function EnvRefBadClientThrowsAtCallTime() -> string {
    {
        EnvRefBadClientFn_spec();
        "resolved-unexpectedly"
    } catch (e) {
        ai.errors.InvalidRequest => "threw-at-call-time"
    }
}

// ─── tests ───────────────────────────────────────────────────────────────────

test "env_ref_sugar_is_a_ref" {
    assert.equal(EnvRefName(), "BAML_TEST_ENV_REF_SOME_VAR")
}

test "env_ref_static_type_is_ref" {
    assert.equal(EnvRefOf().name, "BAML_TEST_ENV_REF_SOME_VAR")
}

test "env_ref_unset_get_is_null" {
    assert.equal(EnvRefUnsetGet(), null)
}

test "env_ref_unset_or_uses_fallback" {
    assert.equal(EnvRefUnsetOr(), "fallback-value")
}

test "env_ref_get_chain_uses_fallback" {
    assert.equal(EnvRefGetChain(), "chained-fallback")
}

test "env_ref_explicit_ref_matches_sugar" {
    assert.equal(EnvRefExplicit(), "explicit-fallback")
}

test "env_ref_client_global_initializes" {
    assert.equal(EnvRefClientId(), "gpt-4o-mini")
}

test "env_ref_client_global_reaches_spec" {
    assert.equal(EnvRefDesugarFnClientId(), "gpt-4o-mini")
}

test "env_ref_dynamic_string_selector_resolves" {
    assert.equal(EnvRefDynClientId(), "gpt-4o-mini")
}

// This test passing at all — alongside the eight above, in the same namespace
// as a client expression that throws — is the evidence that client selection
// happens at call time and not during `$init`.
test "env_ref_client_expr_evaluates_at_call_time" {
    assert.equal(EnvRefBadClientThrowsAtCallTime(), "threw-at-call-time")
}

// The package has an `env/` folder. It is `root.env`, so it doesn't change what
// a bare `env` is in the rest of the package.
test "env_ref_next_to_an_env_namespace" {
    assert.equal(root.env.env_config().variable, "BAML_TEST_IN_ENV_NAMESPACE")
    assert.equal(env.BAML_TEST_ENV_REF_SOME_VAR.name, "BAML_TEST_ENV_REF_SOME_VAR")
}
