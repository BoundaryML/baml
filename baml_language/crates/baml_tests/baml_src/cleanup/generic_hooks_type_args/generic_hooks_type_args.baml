// Runtime hooks on a generic class see the class type argument: each of
// `ToString`, `ToJson`, `Equals.eq`, `Equals.hash` and `Cleanup` calls
// `reflect.Type.of<T>()` and `is T`. A `Cleanup` hook on a class that
// implements `baml.panics.Panic` still sees itself as a `Panic`.

class Log {
    entries: baml.sync.Mutex<string[]>,
}

function ty_tag<T>() -> string throws never {
    let t = reflect.Type.of<T>();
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
            self.log.entries.with((mut xs) -> {
                xs.push(`eq:${ty_tag<T>()}`);
            });
            self.id == other.id && (self.value is T) && (other.value is T)
        }

        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.log.entries.with((mut xs) -> {
                xs.push(`hash:${ty_tag<T>()}`);
            });
            self.id.hash(state);
        }
    }

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            self.log.entries.with((mut xs) -> {
                xs.push(`clean:${ty_tag<T>()}:${self.id}`);
            });
        }
    }
}

class PanicResource<T> {
    code: int,
    log: Log,

    implements baml.panics.Panic {}

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            let is_p = self is baml.panics.Panic;
            self.log.entries.with((mut xs) -> {
                xs.push(`panic_clean:${is_p}:${ty_tag<T>()}:${self.code}`);
            });
        }
    }
}

function drop_hooked(log: Log) -> void throws never {
    let a: HookBox<int> = HookBox { id: 1, value: 10, log: log.clone() };
    let b: PanicResource<string> = PanicResource { code: 99, log: log.clone() };
    let _ = a.id + b.code;
}

function has_entry(log: Log, entry: string) -> bool throws never {
    log.entries.with((mut xs) -> {
        xs.some((e: string) -> bool { e == entry })
    })
}

function has_wrong(log: Log) -> bool throws never {
    log.entries.with((mut xs) -> {
        xs.some((e: string) -> bool { e.includes("WRONG") })
    })
}

function cleanup_hooks_log() -> Log throws never {
    let log = Log { entries: baml.sync.Mutex.new([]) };
    drop_hooked(log);
    baml.sys.collect_garbage();
    let p = 0;
    while (p < 40) {
        let _pad = `gc_pad_${p}`;
        p += 1;
    }
    baml.sys.collect_garbage();
    log
}

test "to_string and to_json hooks see the class type argument" {
    let log = Log { entries: baml.sync.Mutex.new([]) };
    let bi: HookBox<int> = HookBox { id: 7, value: 42, log: log.clone() };
    let bs: HookBox<string> = HookBox { id: 8, value: "hi", log: log.clone() };
    assert.equal(`${bi},${bs}`, "Box<int>(7),Box<string>(8)")
    assert.equal(baml.json.stringify(bi), "{\"ty\":\"int\",\"id\":7}")
    assert.equal(baml.json.stringify(bs), "{\"ty\":\"string\",\"id\":8}")
}

test "eq and hash hooks see the class type argument during map lookup" {
    let log = Log { entries: baml.sync.Mutex.new([]) };
    let m: map<HookBox<int>, int> = {};
    let k1: HookBox<int> = HookBox { id: 5, value: 100, log: log.clone() };
    let k2: HookBox<int> = HookBox { id: 5, value: 200, log: log.clone() };
    m[k1] = 555;
    assert.equal(m[k2], 555)
    assert.is_true(k1 == k2)
    assert.is_true(has_entry(log, "eq:int"))
    assert.is_true(has_entry(log, "hash:int"))
    assert.is_true(!has_wrong(log))
}

test "cleanup hooks see the class type argument and the panic interface" {
    let log = cleanup_hooks_log();
    assert.is_true(has_entry(log, "clean:int:1"))
    assert.is_true(has_entry(log, "panic_clean:true:string:99"))
    assert.is_true(!has_wrong(log))
}
