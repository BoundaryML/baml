class Log {
    tag: string,
    lines: string[],
    events: baml.sync.Mutex<string[]>,

    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push("drop:" + self.tag);
            });
        }
    }
}

function consume(own l: Log) -> void throws never {
    l.events.with((ev) -> {
        ev.push("consume:" + l.tag);
    });
}

function run_case() -> string throws never {
    own events = baml.sync.Mutex.new<string[]>([]);

    // 1. Shared closure owning `Log`: drop runs ONCE at `drop show`, NOT after each call.
    {
        own log = Log {
            tag: "S",
            lines: ["a", "b"],
            events: events.clone(),
        };
        own show = () -> |own log| {
            log.events.with((ev) -> {
                ev.push("show:" + log.lines.length().to_string());
            });
        };
        show();
        show();
        events.with((ev) -> {
            ev.push("before-drop-show");
        });
        drop show;
        events.with((ev) -> {
            ev.push("after-drop-show");
        });
    }

    // 2. Once closure consuming captured `Log`: drop runs ONCE inside `consume`,
    // NOT a second time when `finish` exits scope.
    {
        own log = Log {
            tag: "O",
            lines: ["x"],
            events: events.clone(),
        };
        own finish = () -> |own log| {
            consume(own log);
        };
        finish();
        events.with((ev) -> {
            ev.push("after-finish");
        });
    }

    // 3. Uncalled once closure still drops its captured `Log` once on scope exit.
    {
        own log = Log {
            tag: "U",
            lines: ["u"],
            events: events.clone(),
        };
        own unused = () -> |own log| {
            consume(own log);
        };
        events.with((ev) -> {
            ev.push("before-drop-unused");
        });
    }

    events.with((ev) -> { ev.join(",") })
}

test "closure drop and once consumption" {
    assert.equal(
        run_case(),
        "show:2,show:2,before-drop-show,drop:S,after-drop-show,consume:O,drop:O,after-finish,before-drop-unused,drop:U",
    )
}
