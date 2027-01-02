// Boundary tests for `binding_lifetime`: global before first read and `defer`
// seeing post-NLL state without dry-run pollution.
//
// Migrated from `binding_lifetime_global_before_read_and_defer_no_dry_run_pollution`
// in `crates/baml_compiler2_borrowck/tests/bep110_boundaries.rs`.

global CONFIG: int[] = [1, 2, 3];

function sink(_a: unknown) -> void throws never {}

function check_global_and_defer(own xs: int[]) -> void throws never {
    // 1. `binding_lifetime CONFIG` before first read -> Borrows, reason: null, depends_on: []
    own cfg_info = binding_lifetime CONFIG;
    assert.equal(cfg_info.level, reflect.BindingLevel.Borrows);
    assert.equal(cfg_info.depends_on, []);
    assert.equal(cfg_info.reason, null);

    borrow r = xs;
    defer {
        // 2. At registration time `r` was STILL LIVE (so dry-run would have recorded `Borrows`,
        //    reason: "lent to `r`"). At actual block-exit defer execution, `r` has ALREADY ended
        //    via NLL (before `defer` runs!), so `xs` is `Owns` with `reason: null`.
        own xs_info = binding_lifetime xs;
        assert.equal(xs_info.level, reflect.BindingLevel.Owns);
        assert.equal(xs_info.depends_on, []);
        assert.equal(xs_info.reason, null);
    }
    sink(r);
}

test "global before read and defer no dry-run pollution" {
    check_global_and_defer(own [10, 20]);
}
