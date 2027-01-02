// BEP-042 Part 3 — `Context` cause-chain tests.
//
// Every catch lands its error with a `Context`. A new throw whose PC lies in a
// handler body chains onto that handler's caught error (`vm.rs`
// `find_cause_context` over each function's handler-context table); a caught
// error raised again carries its own context, trace and cause intact.
//
// Test functions use a unique `ec_<test>_` prefix because the corpus shares
// one namespace. Some tests use `..._check() -> bool` helpers instead of
// directly returning values (locals must not live in test blocks — local-boxing
// VM bug), built with `string.includes`, `string.index_of`, and
// `split(sep).length()`.

// ─── single_error_root_cause_is_self ──────────────────────────────────────────
// Shipped single-link behavior: a lone caught error has no cause, so
// `root_cause()` is the error itself.

function ec_single_boom() -> string {
    throw "kaboom";
}

function ec_single_main() -> string {
    ec_single_boom() catch (e, ctx) {
        _ => {
            borrow rc = ctx.root_cause();
            match (rc.error) {
                borrow s: string => s,
                _ => "unexpected non-string error",
            }
        },
    }
}

test "single_error_root_cause_is_self" {
    assert.equal(ec_single_main(), "kaboom")
}

// ─── nested_catch_chains_to_handled_error ─────────────────────────────────────
// Nested `catch`: throwing a different error while handling one chains the
// new error onto the error being handled (Python `__context__`-style).

function ec_nested_fail_a() -> string {
    throw "A";
}

function ec_nested_fail_b() -> string {
    throw "B";
}

function ec_nested_main() -> string {
    ec_nested_fail_a() catch (e, ctx) {
        _ => {
            // B is thrown while A is being handled -> B.cause == A.
            ec_nested_fail_b() catch (e2, ctx2) {
                _ => {
                    borrow rc = ctx2.root_cause();
                    match (rc.error) {
                        borrow s: string => s,
                        _ => "no cause found",
                    }
                },
            }
        },
    }
}

test "nested_catch_chains_to_handled_error" {
    assert.equal(ec_nested_main(), "A")
}

// ─── hazard_a_nested_construct_in_catch_arm_chains_to_outer_error ─────────────
// HAZARD A — handler-body PC coverage.
//
// A throw inside a `catch` arm body must chain onto the error that arm is
// handling, even when the arm contains out-of-line constructs (a nested
// `defer` pad and a nested `catch`) that fragment the handler body across
// basic blocks.

function ec_hazard_a_fail_outer() -> string {
    throw "E";
}

function ec_hazard_a_fail_inner() -> string {
    throw "Y";
}

function ec_hazard_a_main() -> string {
    ec_hazard_a_fail_outer() catch (e, ctx) {
        _ => {
            defer {}
            ec_hazard_a_fail_inner() catch (e2, ctx2) {
                _ => {
                    borrow rc = ctx2.root_cause();
                    match (rc.error) {
                        borrow s: string => s,
                        _ => "MISSED: enclosing handled error not found in chain",
                    }
                },
            }
        },
    }
}

test "hazard_a_nested_construct_in_catch_arm_chains_to_outer_error" {
    assert.equal(ec_hazard_a_main(), "E")
}

// ─── no_match_rethrow_does_not_self_chain ─────────────────────────────────────
// A *rethrow* must not graft a spurious cause link. When a `catch` has no
// matching arm, the error re-raises (the no-match fall-through, which the VM
// flags as a rethrow). The re-raise executes from the catch's own dispatch
// block, which lies inside that catch's handler body — so without the rethrow
// guard the cause pre-walk would chain the re-raised "B" onto the very error
// the catch is examining (also "B"), a self-link. Because nothing was being
// handled when "B" arose, its `cause` must stay empty.

function ec_rethrow_fail_b() -> string {
    throw "B";
}

function ec_rethrow_main() -> string {
    // The inner catch binds `ictx`, so "B" is materialized into its context
    // slot. The arm does not match the string "B", so "B" re-raises from the
    // dispatch block — which must NOT chain "B" onto its own context.
    (ec_rethrow_fail_b() catch (inner, ictx) {
        baml.errors.InvalidArgument => { "unreachable" },
    }) catch (e2, ctx2) {
        _ => {
            match (ctx2.cause) {
                null => "no cause",
                borrow c: baml.errors.Context => "MISCHAINED: rethrow self-linked",
            }
        },
    }
}

test "no_match_rethrow_does_not_self_chain" {
    assert.equal(ec_rethrow_main(), "no cause")
}

// ─── throw_after_catch_in_layout_gap_does_not_chain ───────────────────────────
// Per-block handler-body coverage. A throw in code laid out in the PC *gap*
// between a catch arm's fragmented blocks must not be attributed to that
// catch. The first catch fully handles "A"; its arm is fragmented by a nested
// `defer` whose pad is laid out out-of-line, so the later `throw "C"` sits
// between the arm's main block and that pad. A single `[handler_pc, max_end)`
// span would over-cover it and mis-chain "C" onto "A"; per-block ranges keep
// it outside, so "C" has no cause.

function ec_gap_fail_a() -> string {
    throw "A";
}

function ec_gap_fail_c() -> string {
    throw "C";
}

function ec_gap_main() -> string {
    own recovered = ec_gap_fail_a() catch (e, ctx) {
        _ => {
            defer {}
            "recovered"
        },
    };
    // "A" is fully handled; this is a brand-new failure, not "during handling
    // of A". Its context must have no cause.
    ec_gap_fail_c() catch (e2, ctx2) {
        _ => {
            match (ctx2.cause) {
                null => recovered,
                borrow c: baml.errors.Context => "MISCHAINED: gap over-covered",
            }
        },
    }
}

test "throw_after_catch_in_layout_gap_does_not_chain" {
    assert.equal(ec_gap_main(), "recovered")
}

// ─── sibling_defers_that_throw_chain_to_root_cause ────────────────────────────
// Sibling defers that throw while a scope unwinds form a cause chain. `scope`
// throws "X"; three sibling defers each throw while unwinding. They run LIFO
// (C, then B, then A), and each throw is "during handling of" the previous
// in-flight error, so the surviving error "A" chains A -> B -> C -> X.
// `root_cause` walks to the original failure "X".

function ec_sibling_scope() -> string {
    defer {
        throw "A";
    }
    defer {
        throw "B";
    }
    defer {
        throw "C";
    }
    throw "X";
}

function ec_sibling_main() -> string {
    ec_sibling_scope() catch (e, ctx) {
        _ => {
            borrow rc = ctx.root_cause();
            match (rc.error) {
                borrow s: string => s,
                _ => "no root cause found",
            }
        },
    }
}

test "sibling_defers_that_throw_chain_to_root_cause" {
    assert.equal(ec_sibling_main(), "X")
}

// ─── hazard_b_unused_binding_slot_liveness_preserves_cause ────────────────────
// HAZARD B — `error_local` / context-slot liveness across the whole handler
// body. The outer handler binds `ctx` but never reads it, so the cause
// pre-walk's runtime read of the context slot must keep it alive (handled via
// the analysis use-injection in `analysis.rs` + `optimize.rs`).

function ec_hazard_b_fail_outer() -> string {
    throw "E";
}

function ec_hazard_b_fail_inner() -> string {
    throw "Y";
}

function ec_hazard_b_main() -> string {
    ec_hazard_b_fail_outer() catch (e, ctx) {
        _ => {
            own a = 1 + 2;
            own b = a * a;
            own c = b + a;
            ec_hazard_b_fail_inner() catch (e2, ctx2) {
                _ => {
                    borrow rc = ctx2.root_cause();
                    match (rc.error) {
                        borrow s: string => s,
                        _ => "GARBAGE: outer context slot was recolored before the inner throw",
                    }
                },
            }
        },
    }
}

test "hazard_b_unused_binding_slot_liveness_preserves_cause" {
    assert.equal(ec_hazard_b_main(), "E")
}

// ─── defer_on_unwind_preserves_cause_chain ────────────────────────────────────
// B-611 regression — a non-throwing `defer` on the unwind frame must NOT wipe
// the propagating error's cause chain.
//
// `mid` catches "origin" and throws "wrap" (so wrap.cause == origin). A
// `defer {}` armed in `mid` routes that expression-position throw through its
// landing pad, which replays the (empty) defer and then re-raises "wrap"
// unchanged. The pad's transparent re-raise preserves the cause computed at
// wrap's throw site (`thrown_value_causes` in `vm.rs`), so `root_cause`
// walks past "wrap" to the original "origin".

function ec_deferunwind_fail_low() -> string {
    throw "origin";
}

function ec_deferunwind_mid() -> string {
    defer {}
    ec_deferunwind_fail_low() catch (e, ctx) {
        _ => throw "wrap",
    }
}

function ec_deferunwind_main() -> string {
    ec_deferunwind_mid() catch (e, ctx) {
        _ => {
            borrow rc = ctx.root_cause();
            match (rc.error) {
                borrow s: string => s,
                _ => "LOST: cause chain wiped by the defer re-raise",
            }
        },
    }
}

test "defer_on_unwind_preserves_cause_chain" {
    assert.equal(ec_deferunwind_main(), "origin")
}

// ─── defer_on_unwind_preserves_to_string_chain ────────────────────────────────
// B-611 — the rendered chain must keep its "During handling of..." section
// across the defer re-raise. Same shape as above, but return `to_string`: the
// full chain (origin, then wrap) must survive, not just the surviving "wrap".

function ec_tostring_fail_low() -> string {
    throw "origin";
}

function ec_tostring_mid() -> string {
    defer {}
    ec_tostring_fail_low() catch (e, ctx) {
        _ => throw "wrap",
    }
}

function ec_tostring_main() -> string {
    ec_tostring_mid() catch (e, ctx) {
        _ => ctx.to_string(),
    }
}

function ec_tostring_check() -> bool {
    own rendered = ec_tostring_main();
    // missing chain separator => the defer re-raise dropped the cause
    own has_sep = rendered.includes("During handling of the above error, another error occurred");
    own has_origin = rendered.includes("origin");
    own has_wrap = rendered.includes("wrap");
    has_sep && has_origin && has_wrap
}

test "defer_on_unwind_preserves_to_string_chain" {
    assert.is_true(ec_tostring_check())
}

// ─── defer_with_body_preserves_cause_chain ────────────────────────────────────
// B-611 — a NON-empty (but non-throwing) defer body must behave the same: it
// is the pad's transparent re-raise, not empty-block elimination, that must
// preserve the cause. The defer mutates an outer local (a real, observable
// body) yet does not throw.

function ec_deferbody_fail_low() -> string {
    throw "origin";
}

function ec_deferbody_mid() -> string {
    own marker = "start";
    defer {
        marker = marker + "-cleanup";
    }
    ec_deferbody_fail_low() catch (e, ctx) {
        _ => throw "wrap",
    }
}

function ec_deferbody_main() -> string {
    ec_deferbody_mid() catch (e, ctx) {
        _ => {
            borrow rc = ctx.root_cause();
            match (rc.error) {
                borrow s: string => s,
                _ => "LOST: cause chain wiped by the defer re-raise",
            }
        },
    }
}

test "defer_with_body_preserves_cause_chain" {
    assert.equal(ec_deferbody_main(), "origin")
}

// ─── nested_defers_nonthrowing_preserve_cause ─────────────────────────────────
// B-611 — two stacked non-throwing defers on the unwind frame each add a
// transparent re-raise; the cause must survive all of them.

function ec_stackdefers_fail_low() -> string {
    throw "origin";
}

function ec_stackdefers_mid() -> string {
    defer {}
    defer {}
    ec_stackdefers_fail_low() catch (e, ctx) {
        _ => throw "wrap",
    }
}

function ec_stackdefers_main() -> string {
    ec_stackdefers_mid() catch (e, ctx) {
        _ => {
            borrow rc = ctx.root_cause();
            match (rc.error) {
                borrow s: string => s,
                _ => "LOST: cause chain wiped by a stacked defer re-raise",
            }
        },
    }
}

test "nested_defers_nonthrowing_preserve_cause" {
    assert.equal(ec_stackdefers_main(), "origin")
}

// ─── defer_that_throws_still_chains_through_wrap ──────────────────────────────
// B-611 regression guard — a defer whose body ITSELF throws must still build
// the full chain. `mid` catches "origin" and throws "wrap"; the armed defer
// then throws "cleanup" while "wrap" is unwinding. The result chains
// cleanup -> wrap -> origin (cleanup is "during handling of" wrap, wrap is
// "during handling of" origin). `root_cause` reaches "origin" and the middle
// "wrap" link is not dropped — confirming the fix preserves a pre-existing
// chain even when the defer contributes a fresh link on top of it.

function ec_deferthrow_fail_low() -> string {
    throw "origin";
}

function ec_deferthrow_mid() -> string {
    defer {
        throw "cleanup";
    }
    ec_deferthrow_fail_low() catch (e, ctx) {
        _ => throw "wrap",
    }
}

function ec_deferthrow_main() -> string {
    ec_deferthrow_mid() catch (e, ctx) {
        _ => ctx.to_string(),
    }
}

function ec_deferthrow_check() -> bool {
    own rendered = ec_deferthrow_main();
    // Oldest -> newest: origin, wrap, cleanup — all three present, in order.
    own origin_at = rendered.index_of("origin") ?? -1;
    own wrap_at = rendered.index_of("wrap") ?? -1;
    own cleanup_at = rendered.index_of("cleanup") ?? -1;
    own all_present = origin_at >= 0 && wrap_at >= 0 && cleanup_at >= 0;
    own ordered = origin_at < wrap_at && wrap_at < cleanup_at;
    // Two chain separators (origin->wrap->cleanup) => split yields 3 pieces.
    own pieces = rendered
        .split("During handling of the above error, another error occurred")
        .length();
    all_present && ordered && pieces == 3
}

test "defer_that_throws_still_chains_through_wrap" {
    assert.is_true(ec_deferthrow_check())
}

// ─── structural rendering of arbitrary errors ───────────────────────────────

class EcRenderDetail {
    label: string,

    implements baml.ToString {
        function to_string(self) -> string throws never {
            "DETAIL OVERRIDE"
        }
    }
}

class EcRenderAppError {
    message: string,
    detail: EcRenderDetail,

    implements baml.ToString {
        function to_string(self) -> string throws never {
            "ERROR OVERRIDE"
        }
    }
}

function ec_render_class_error() -> string {
    (
        throw EcRenderAppError {
            message: "boom",
            detail: EcRenderDetail { label: "visible" },
        }
    ) catch (e, ctx) {
        _ => ctx.to_string(),
    }
}

test "class error rendering keeps identity and structural fields" {
    own rendered = ec_render_class_error();
    assert.contains(
        rendered,
        `user.errorcontext.EcRenderAppError { message: "boom", detail: user.errorcontext.EcRenderDetail { label: "visible" } }`,
    );
    assert.is_true(!rendered.includes("OVERRIDE"))
}

function ec_render_map_error() -> string {
    (throw { "first": "alpha", "second": "beta" }) catch (e, ctx) {
        _ => ctx.to_string(),
    }
}

test "non-class error rendering is structural" {
    own rendered = ec_render_map_error();
    assert.contains(rendered, `{"first": "alpha", "second": "beta"}`);
    assert.is_true(!rendered.includes("<error>"))
}

// Self-referential object cycles are statically rejected by BEP-110 ownership.
function ec_recursive_error_rejected() -> void throws never {
    own _ = reflect.Package._compile(
        { "main.baml": `
            class EcRecursiveError {
                mut next: EcRecursiveError?,
            }
            function ec_render_recursive_error() -> string {
                own error = EcRecursiveError { next: null };
                error.next = error;
                (throw error) catch (e, ctx) {
                    _ => ctx.to_string(),
                }
            }
        ` },
        {},
        {},
    ) catch (err) {
        reflect.errors.CompilationError => {
            assert.is_true(err.diagnostics.length() > 0);
            for (borrow d in err.diagnostics) {
                if (d.code == "E0206") {
                    return;
                }
            }
            baml.sys.panic("expected E0206 for cyclic EcRecursiveError")
        },
    };
    baml.sys.panic("expected cyclic EcRecursiveError to fail compilation")
}

test "structural error rendering truncates object cycles" {
    ec_recursive_error_rejected()
}

class EcBudgetLink {
    next: EcBudgetLink?,
}

function ec_make_budget_chain(depth: int) -> EcBudgetLink {
    if (depth <= 0) {
        EcBudgetLink { next: null }
    } else {
        EcBudgetLink {
            next: ec_make_budget_chain(depth - 1),
        }
    }
}

function ec_render_deep_error() -> string {
    own first_link = ec_make_budget_chain(40);
    (throw first_link) catch (e, ctx) {
        _ => ctx.to_string(),
    }
}

function ec_render_wide_error() -> string {
    own values: int[] = [];
    own i = 0;
    while (i < 300) {
        values.push(i);
        i += 1;
    }
    (throw values) catch (e, ctx) {
        _ => ctx.to_string(),
    }
}

test "structural error rendering enforces depth and node budgets" {
    own deep = ec_render_deep_error();
    own wide = ec_render_wide_error();
    assert.contains(deep, "…");
    assert.contains(wide, "…");
    assert.equal(wide.split("…").length(), 2);
    assert.is_true(wide.length() < 2000)
}

// ─── a_rethrow_carries_its_own_context ───────────────────────────────────────
// A caught error raised again carries the context it was caught with. An equal
// value thrown elsewhere in the meantime (the same string literal, the same
// throw site, an equal int) is a different error: it neither replaces the
// rethrown error's trace nor becomes its cause.

function ec_last_line(ctx: baml.errors.Context) -> int {
    borrow frames = ctx.stack_trace.frames;
    frames[frames.length() - 1].line
}

function ec_last_function(ctx: baml.errors.Context) -> string {
    borrow frames = ctx.stack_trace.frames;
    frames[frames.length() - 1].function_name
}

function ec_cause_error(ctx: baml.errors.Context) -> string {
    match (ctx.cause) {
        null => "none",
        borrow c: baml.errors.Context => string.from(c.error),
    }
}

function ec_same_literal_rethrow() -> string {
    own first = -1;
    {
        {
            throw "same";
        } catch (e, ctx) {
            _ => {
                first = ec_last_line(ctx);
                {
                    throw "same";
                } catch (e2) {
                    _ => {},
                }
                throw e;
            },
        }
    } catch (e, ctx) {
        _ => `same line: ${ec_last_line(ctx) == first}, cause: ${ec_cause_error(ctx)}`,
    }
}

test "a rethrow keeps its trace when the same literal is thrown again" {
    assert.equal(ec_same_literal_rethrow(), "same line: true, cause: none")
}

function ec_throw_same() -> void throws string {
    throw "same";
}

function ec_same_site_rethrow() -> string {
    {
        ec_throw_same() catch (e, ctx) {
            _ => {
                ec_throw_same() catch (e2) {
                    _ => {},
                }
                throw e;
            },
        };
        "not thrown"
    } catch (e, ctx) {
        _ => `cause: ${ec_cause_error(ctx)}`,
    }
}

test "a rethrow does not become its own cause when its site throws again" {
    assert.equal(ec_same_site_rethrow(), "cause: none")
}

// A closure capturing the caught error keeps it in a cell; throwing it is
// still a rethrow.
function ec_captured_rethrow() -> string {
    own first = -1;
    {
        {
            throw "captured";
        } catch (e, ctx) {
            _ => {
                first = ec_last_line(ctx);
                own peek = () -> string { e };
                own _ = peek();
                throw e;
            },
        }
    } catch (e, ctx) {
        _ => `same line: ${ec_last_line(ctx) == first}, cause: ${ec_cause_error(ctx)}`,
    }
}

test "a rethrow keeps its trace when a closure captures the caught error" {
    assert.equal(ec_captured_rethrow(), "same line: true, cause: none")
}

function ec_throw_one() -> void throws int {
    throw 1;
}

function ec_equal_int_rethrow() -> bool {
    {
        ec_throw_one() catch (e) {
            _ => {
                {
                    throw 1;
                } catch (e2) {
                    _ => {},
                }
                throw e;
            },
        };
        false
    } catch (e, ctx) {
        _ => ec_last_function(ctx).ends_with("ec_throw_one"),
    }
}

test "a rethrow keeps its trace when an equal int is thrown elsewhere" {
    assert.is_true(ec_equal_int_rethrow())
}

// ─── a_throw_in_any_catch_arm_chains_to_the_caught_error ─────────────────────
// Every catch lands its error with a context, bound or not, so a new error
// thrown while handling it takes it as its cause.

function ec_unbound_context_chain() -> string {
    {
        {
            throw "inner";
        } catch (e) {
            _ => {
                throw "outer";
            },
        }
    } catch (e, ctx) {
        _ => ec_cause_error(ctx),
    }
}

test "a throw in a catch that binds no context chains to the caught error" {
    assert.equal(ec_unbound_context_chain(), "inner")
}

// A binding reassigned before its `throw` no longer holds the caught error, so
// throwing it is a new error, during handling of the caught one.

function ec_throw_named(name: string) -> void throws string {
    throw name;
}

function ec_reassigned_rethrow() -> string {
    {
        ec_throw_named("caught") catch (e) {
            _ => {
                e = "replacement";
                throw e;
            },
        };
        "not thrown"
    } catch (e, ctx) {
        _ => `${string.from(ctx.error)} caused by ${ec_cause_error(ctx)}`,
    }
}

test "throwing a reassigned catch binding is a new error" {
    assert.equal(ec_reassigned_rethrow(), "replacement caused by caught")
}

// A lambda's locals are its own: a throw inside one, called while an error is
// handled, is a new error during that handling, never a rethrow.

function ec_lambda_throw_chain() -> string {
    {
        ec_throw_named("caught") catch (e) {
            _ => {
                own fail = () -> void throws string {
                    own own = "from lambda";
                    throw own;
                };
                fail()
            },
        };
        "not thrown"
    } catch (e, ctx) {
        _ => `${string.from(ctx.error)} caused by ${ec_cause_error(ctx)}`,
    }
}

test "a throw inside a lambda during handling chains to the caught error" {
    assert.equal(ec_lambda_throw_chain(), "from lambda caused by caught")
}
