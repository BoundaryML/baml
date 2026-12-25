// A second, small program (tests/library_e2e.rs): two libraries in one
// process, shutdown and init again, the exported symbols.

function which() -> string throws never { "other" }

function triple(x: int) -> int throws never { x * 3 }

function late(ms: int) -> string {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    `late ${ms}`
}

function count_up(n: int) -> int throws never {
    let i = 0;
    let s = 0;
    while (i < n) {
        s += i % 7;
        i += 1;
    }
    s
}
