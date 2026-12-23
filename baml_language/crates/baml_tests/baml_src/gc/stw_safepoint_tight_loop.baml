// Stop-the-world collections requested while other tasks run call-free loops.
// A loop with no calls and no allocation must still reach a safepoint on its
// back edge, or the collector waits forever; a hang here is the failure mode.

function stwh_tight_hog(iters: int) -> int throws never {
    let acc = 0;
    let i = 0;
    while (i < iters) {
        acc = (acc * 31 + i) & 1073741823;
        i += 1;
    }
    acc
}

function stwh_alloc_gc_storm(rounds: int) -> int throws never {
    let last = 0;
    let r = 0;
    while (r < rounds) {
        let s = `round_${r}_payload_data`;
        last += s.length();
        if (r % 5 == 0) {
            baml.sys.collect_garbage();
        }
        r += 1;
    }
    last
}

class StwhResult {
    hogs_equal: bool
    storms_equal: bool
    storm_total: int
}

function stwh_run() -> StwhResult throws never {
    let hog1 = spawn { stwh_tight_hog(5000000) };
    let hog2 = spawn { stwh_tight_hog(5000000) };
    let gc1 = spawn { stwh_alloc_gc_storm(200) };
    let gc2 = spawn { stwh_alloc_gc_storm(200) };
    let r1 = await hog1;
    let r2 = await hog2;
    let g1 = await gc1;
    let g2 = await gc2;
    StwhResult { hogs_equal: r1 == r2, storms_equal: g1 == g2, storm_total: g1 }
}

test "tight_loops_finish_and_agree_while_collections_run" {
    assert.is_true(stwh_run().hogs_equal)
}

test "collecting_tasks_agree_while_tight_loops_run" {
    assert.is_true(stwh_run().storms_equal)
}

test "collecting_tasks_make_progress_while_tight_loops_run" {
    assert.is_true(stwh_run().storm_total > 0)
}
