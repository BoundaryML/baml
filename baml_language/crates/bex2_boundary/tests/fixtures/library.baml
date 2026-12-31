// The outer half's end-to-end fixture (tests/library_e2e.rs): lifecycle,
// statuses, deadlines, cancel, admission, take, events, the sync slot and
// replies, shutdown. Only scalars, strings and classes cross.

class Address {
    street: string,
    zip: int,
}

class Person {
    name: string,
    age: int,
    address: Address,
}

class Boom {
    code: int,
    msg: string,
}

function echo_int(x: int) -> int throws never { x }

function echo_string(x: string) -> string throws never { x }

function birthday(p: Person) -> Person throws never {
    Person { name: p.name, age: p.age + 1, address: p.address }
}

function throws_boom(code: int) -> int throws Boom {
    throw Boom { code: code, msg: "kaboom" }
}

function panics() -> int {
    baml.sys.panic("bad")
}

function divide(a: int, b: int) -> int {
    a / b
}

function exits(code: int) -> int {
    baml.sys.exit(code)
}

function spin(n: int) -> int throws never {
    let i = 0;
    let s = 0;
    while (i < n) {
        s += i % 7;
        i += 1;
    }
    s
}

// Computes until `t` is cancelled. It never waits, so a sync call of it holds
// its guest until then.
function spin_until(t: baml.spawn.CancelToken) -> int throws never {
    let i = 0;
    while (!t.is_cancelled()) {
        i += 1;
    }
    i
}

function nap(ms: int) -> int {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    ms
}

function nap_catch(ms: int) -> string {
    let r = {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
        "slept"
    } catch_all_panics (e) {
        _ => "caught",
    };
    r
}

function fanout(n: int) -> int {
    let fs: baml.future.Future<int, never>[] = [];
    let i = 0;
    while (i < n) {
        let k = i;
        fs.push(spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
            k
        });
        i += 1;
    }
    let total = 0;
    let j = 0;
    while (j < n) {
        total += await fs[j];
        j += 1;
    }
    total
}

// `n` tasks that each sleep `ms`, awaited in order: the call parks on its
// first child at once, whatever `n` is (`sleeping_call_times_out`).
function fanout_sleep(n: int, ms: int) -> int {
    let fs: baml.future.Future<int, never>[] = [];
    let i = 0;
    while (i < n) {
        let k = i;
        fs.push(spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
            k
        });
        i += 1;
    }
    let total = 0;
    let j = 0;
    while (j < n) {
        total += await fs[j];
        j += 1;
    }
    total
}

function apply(f: (int) -> int, x: int) -> int { f(x) }

function call_many(f: (int) -> int, n: int) -> int {
    let i = 0;
    let s = 0;
    while (i < n) {
        s += f(i);
        i += 1;
    }
    s
}

function call_in_task(f: (int) -> int, x: int) -> int {
    let fut = spawn { f(x) };
    await fut
}

function call_catch(f: (int) -> int) -> string {
    let r = {
        let _ = f(1);
        "no"
    } catch (e) {
        _ => "caught",
    };
    r
}

function two_hosts(f: (int) -> int throws never) -> int {
    let a = spawn { f(1) };
    let b = spawn { f(2) };
    (await a) + (await b)
}

function call_later(f: (int) -> int throws never, ms: int) -> int {
    let _t = spawn {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
        f(1)
    };
    0
}

function churn(n: int) -> int throws never {
    let i = 0;
    let total = 0;
    while (i < n) {
        let xs = [i, i + 1, i + 2];
        total += xs.length();
        i += 1;
    }
    total
}

// Never waits, and calls Rust functions of the standard library, directly and
// from the runtime, which hashes and compares the map key.
function std_work(n: int) -> int throws never {
    let text = n.to_string() + "-" + n.to_string();
    let seen: map<string[], string[]> = {};
    seen.set(text.split("-"), text.split("-"));
    let same = seen.get([n.to_string(), n.to_string()]) == text.split("-");
    if (same && text.starts_with(n.to_string())) { text.split("-").length() } else { 0 }
}

// Function values and futures as handles (calls with target kind 1).

function add2(a: int, b: int) -> int throws never { a + b }

function make_adder(n: int) -> (int) -> int throws never {
    (x: int) -> int { x + n }
}

function get_add2() -> (int, int) -> int throws never { add2 }

function make_failer() -> (int) -> int throws Boom {
    (x: int) -> int throws Boom { throw Boom { code: x, msg: "from a value" } }
}

function make_napper() -> (int) -> int throws never {
    (ms: int) -> int {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
        ms
    }
}

function make_adders(n: int) -> ((int) -> int throws never)[] throws never {
    [(x: int) -> int { x + n }, (x: int) -> int { x + n + 1 }]
}

function echo_fn(f: (int) -> int throws never) -> (int) -> int throws never { f }

function make_person_fn() -> (Person) -> Person throws never {
    (p: Person) -> Person { Person { name: p.name, age: p.age * 2, address: p.address } }
}

function make_token() -> baml.spawn.CancelToken throws never {
    baml.spawn.CancelToken.new()
}

function start_nap(ms: int) -> baml.future.Future<int, never> {
    spawn { nap(ms) }
}

function await_nap(f: baml.future.Future<int, never>) -> int { await f }

function cancel_it(t: baml.spawn.CancelToken) -> int throws never { t.cancel() }
