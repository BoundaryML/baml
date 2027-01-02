class Ticket {
    id: int,
    log: baml.sync.Mutex<string[]>,

    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.log.with((ev) -> {
                ev.push("drop:" + self.id.to_string());
            });
        }
    }
}

function run_if_case(flag: bool, log: baml.sync.Mutex<string[]>) -> void throws never {
    own t = Ticket {
        id: if (flag) { 1 } else { 2 },
        log: log.clone(),
    };
    if (flag) {
        own moved = t;
        log.with((ev) -> {
            ev.push("in-if:" + moved.id.to_string());
        });
    }
    log.with((ev) -> {
        ev.push("after-if");
    });
}

function run_match_case(n: int, log: baml.sync.Mutex<string[]>) -> void throws never {
    own t = Ticket {
        id: n,
        log: log.clone(),
    };
    match (n) {
        10 => {
            own moved = t;
            log.with((ev) -> {
                ev.push("arm:" + moved.id.to_string());
            });
        },
        _ => {
            log.with((ev) -> {
                ev.push("other");
            });
        },
    }
    log.with((ev) -> {
        ev.push("after-match");
    });
}

function run_case() -> string throws never {
    own log = baml.sync.Mutex.new<string[]>([]);
    run_if_case(true, log);
    run_if_case(false, log);
    run_match_case(10, log);
    run_match_case(20, log);
    log.with((ev) -> { ev.join(",") })
}

test "conditional move drop flags" {
    assert.equal(
        run_case(),
        "in-if:1,drop:1,after-if,after-if,drop:2,arm:10,drop:10,after-match,other,after-match,drop:20",
    )
}
