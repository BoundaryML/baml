//! Programs whose tasks all wait: for each other, or for something that comes.

use crate::{Program, json, prints, throws};

const DEADLOCK: &str = "deadlock: all BAML tasks are blocked with no pending timers";

pub(crate) const PROGRAM: Program = Program {
    source: r#"
function recv_forever() -> int { baml.sync.Channel<int>.unbounded().recv() }
function forget_a_permit(s: baml.sync.Semaphore) -> null { let _p = s.acquire(); null }
// Every round waits until the permit forgotten in it has been collected.
function forget_permits(rounds: int) -> int {
    let s = baml.sync.Semaphore.new(1);
    let done = 0;
    for (let i = 0; i < rounds; i += 1) {
        forget_a_permit(s);
        done += scope {
            let f = spawn with s { 1 };
            await f
        };
    }
    done
}
function acquire_twice() -> int {
    let s = baml.sync.Semaphore.new(1);
    let a = s.acquire();
    let b = s.acquire();
    a.release();
    b.release();
    1
}
class Stuck {
    c: baml.sync.Channel<int>,
    implements baml.Drop {
        function drop(last self) -> void throws never { self.c.recv() catch_all (e) { _ => 0 }; }
    }
}
function forget_stuck(own c: baml.sync.Channel<int>) -> null { let _s = Stuck { c: own c }; null }
function collect_waits_for_cleanup() -> int {
    forget_stuck(baml.sync.Channel<int>.unbounded());
    baml.sys.collect_garbage();
    1
}
function wait_for_each_other() -> int {
    let a = baml.sync.Channel<int>.unbounded();
    let b = baml.sync.Channel<int>.unbounded();
    scope {
        let one = spawn { a.send(b.recv()) };
        let two = spawn { b.send(a.recv()) };
        await one;
        await two;
    }
    1
}

function slow_send() -> int {
    let c = baml.sync.Channel<int>.unbounded();
    scope {
        let _f = spawn { baml.sys.sleep(baml.time.Duration.from_milliseconds(700)); c.send(7) };
        c.recv()
    }
}

function sleep_at(n: int) -> int {
    if (n == 0) { baml.sys.sleep(baml.time.Duration.from_milliseconds(1)); return 0; }
    1 + sleep_at(n - 1)
}
function sleep_while_deep() -> int {
    scope {
        let tasks = [spawn { sleep_at(6000) }, spawn { sleep_at(5000) }, spawn { sleep_at(4000) }];
        let sum = 0;
        for (own t in tasks) { sum += await t; }
        sum
    }
}
"#,
    rows: &[
        json!("sleep_while_deep", "{}", prints("15000")),
        json!("recv_forever", "{}", throws(DEADLOCK)),
        json!("acquire_twice", "{}", throws(DEADLOCK)),
        json!("forget_permits", r#"{"rounds": 25}"#, prints("25")),
        json!("collect_waits_for_cleanup", "{}", throws(DEADLOCK)),
        json!("wait_for_each_other", "{}", throws(DEADLOCK)),
        json!("slow_send", "{}", prints("7")),
    ],
};
