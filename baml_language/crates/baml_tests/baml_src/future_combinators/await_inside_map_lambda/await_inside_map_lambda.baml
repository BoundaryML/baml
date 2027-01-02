// Repro: awaiting inside a `.map()` lambda (closure invoked by a native
// `YieldToCall` continuation). The lambda param must survive the await
// suspend/resume.

function one() -> int {
    1
}

function two() -> int {
    2
}

function three() -> int {
    3
}

function main() -> int {
    own rs = scope {
        own fs = [spawn { one() }, spawn { two() }, spawn { three() }];
        [0, 1, 2].map((i) -> |mut fs| {
            own v = await fs.remove(0);
            v + i - i
        })
    };
    rs[0] * 100 + rs[1] * 10 + rs[2]
}

test "await_inside_map_lambda" {
    assert.equal(main(), 123)
}
