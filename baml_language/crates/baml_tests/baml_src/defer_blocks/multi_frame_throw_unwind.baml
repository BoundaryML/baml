// A thrown value unwinds through several frames. Each frame's `defer` runs
// exactly once, in unwind order, and a block-level `defer` runs before the
// block's `catch` handles the value. The log pins the exact order.

function mfu_leaf(mut log: string[], should_throw: bool) -> int throws string {
    log.push("leaf");
    if (should_throw) {
        throw "boom"
    }
    42
}

function mfu_middle(mut log: string[], should_throw: bool) -> int throws string {
    defer {
        log.push("mid_defer");
    }
    log.push("mid");
    mfu_leaf(mut log, should_throw) + 1
}

class MfuRun {
    // The block's own value when nothing throws, the handler's string otherwise.
    caught: int | string
    ok_val: int
    log: string[]
}

function mfu_run() -> MfuRun throws never {
    let log: string[] = [];
    let caught = {
        defer {
            log.push("outer_defer");
        }
        mfu_middle_throwing(mut log)
    } catch (e) {
        let msg: string => `caught:${msg}`,
    };
    let ok_val = mfu_middle(mut log, false) catch (_) {
        _ => -1,
    };
    MfuRun { caught: caught, ok_val: ok_val, log: log }
}

function mfu_middle_throwing(mut log: string[]) -> int throws string {
    mfu_middle(mut log, true)
}

test "thrown_value_is_caught_at_the_outer_block" {
    assert.equal(mfu_run().caught, "caught:boom")
}

test "non_throwing_call_returns_its_value" {
    assert.equal(mfu_run().ok_val, 43)
}

test "defers_run_once_each_in_unwind_order_then_non_throwing_path_runs_its_own" {
    assert.equal(
        mfu_run().log,
        ["mid", "leaf", "mid_defer", "outer_defer", "mid", "leaf", "mid_defer"]
    )
}
