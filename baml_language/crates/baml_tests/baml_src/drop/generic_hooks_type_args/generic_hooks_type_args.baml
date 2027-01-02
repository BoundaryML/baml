// Runtime hooks on a generic class see the class type argument: each of
// `ToString`, `ToJson`, `Equals.eq`, `Equals.hash` and `Drop` calls
// `reflect.Type.of<T>()` and `is T`. A `Drop` hook on a class that
// implements `baml.panics.Panic` still sees itself as a `Panic`.

class Log {
    entries: baml.sync.Mutex<string[]>,

    implements baml.Clone {}
}

function ty_tag<T>() -> string throws never {
    own t = reflect.Type.of<T>();
    if (t == reflect.Type.of<int>() && (1 is T) && !("a" is T)) {
        "int"
    } else if (t == reflect.Type.of<string>() && ("a" is T) && !(1 is T)) {
        "string"
    } else {
        "WRONG"
    }
}

class HookBox<T> {
    id: int,
    value: T,
    log: Log,

    implements baml.ToString {
        function to_string(self) -> string throws never {
            `Box<${ty_tag<T>()}>(${self.id})`
        }
    }

    implements baml.ToJson {
        function to_json(self) -> baml.json.json throws never {
            { "ty": ty_tag<T>(), "id": self.id }
        }
    }

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.log.entries.with((g) -> {
                g.push(`eq:${ty_tag<T>()}`);
            });
            self.id == other.id && (self.value is T) && (other.value is T)
        }

        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.log.entries.with((g) -> {
                g.push(`hash:${ty_tag<T>()}`);
            });
            self.id.hash(state);
        }
    }

    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.log.entries.with((g) -> {
            g.push(`clean:${ty_tag<T>()}:${self.id}`);
            })
        }
    }
}

class PanicResource<T> {
    code: int,
    log: Log,

    implements baml.panics.Panic {}

    implements baml.Drop {
        function drop(last self) -> void throws never {
            own is_p = self is baml.panics.Panic;
            self.log.entries.with((g) -> {
            g.push(`panic_clean:${is_p}:${ty_tag<T>()}:${self.code}`);
            })
        }
    }
}

function drop_hooked(log: Log) -> void throws never {
    own a: HookBox<int> = HookBox { id: 1, value: 10, log: log.clone() };
    own b: PanicResource<string> = PanicResource { code: 99, log: log.clone() };
    own _ = a.id + b.code;
}

function has_entry(log: Log, entry: string) -> bool throws never {
    log.entries.with((g) -> {
    g.some((e: string) -> bool { e == entry })
    })
}

function has_wrong(log: Log) -> bool throws never {
    log.entries.with((g) -> {
    g.some((e: string) -> bool { e.includes("WRONG") })
    })
}

function drop_hooks_log() -> Log throws never {
    own log = Log { entries: baml.sync.Mutex.new([]) };
    drop_hooked(log);
    baml.sys.collect_garbage();
    own p = 0;
    while (p < 40) {
        own _pad = `gc_pad_${p}`;
        p += 1;
    }
    baml.sys.collect_garbage();
    log
}

test "to_string and to_json hooks see the class type argument" {
    own log = Log { entries: baml.sync.Mutex.new([]) };
    own bi: HookBox<int> = HookBox { id: 7, value: 42, log: log.clone() };
    own bs: HookBox<string> = HookBox { id: 8, value: "hi", log: log.clone() };
    assert.equal(baml.json.stringify(bi), "{\"ty\":\"int\",\"id\":7}")
    assert.equal(baml.json.stringify(bs), "{\"ty\":\"string\",\"id\":8}")
    assert.equal(`${bi},${bs}`, "Box<int>(7),Box<string>(8)")
}

test "eq and hash hooks see the class type argument during map lookup" {
    own log = Log { entries: baml.sync.Mutex.new([]) };
    own m: map<HookBox<int>, int> = {};
    own k1: HookBox<int> = HookBox { id: 5, value: 100, log: log.clone() };
    own k2: HookBox<int> = HookBox { id: 5, value: 200, log: log.clone() };
    assert.is_true(k1 == k2)
    m.set(own k1, 555);
    assert.equal(m[k2], 555)
    assert.is_true(has_entry(log, "eq:int"))
    assert.is_true(has_entry(log, "hash:int"))
    assert.is_true(!has_wrong(log))
}

test "drop hooks see the class type argument and the panic interface" {
    own log = drop_hooks_log();
    assert.is_true(has_entry(log, "clean:int:1"))
    assert.is_true(has_entry(log, "panic_clean:true:string:99"))
    assert.is_true(!has_wrong(log))
}
