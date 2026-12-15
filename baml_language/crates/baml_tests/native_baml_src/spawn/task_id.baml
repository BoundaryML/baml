// Tests for `baml.spawn.TaskId` (`TaskId.current()`).

function task_id_helper() -> baml.spawn.TaskId {
    baml.spawn.TaskId.current()
}

function task_id_stable_across_await_sleep_and_helpers() -> string {
    let id1 = baml.spawn.TaskId.current();
    let id2 = task_id_helper();
    baml.sys.sleep(baml.time.Duration.from_milliseconds(5));
    let id3 = baml.spawn.TaskId.current();
    let child_id = await spawn { baml.spawn.TaskId.current() };
    let id4 = baml.spawn.TaskId.current();

    let copied = baml.deep_copy(id1);
    let copy_eq = copied == id1;

    // Map key hashing & equality consistency (including deep_copy).
    let table: map<baml.spawn.TaskId, int> = {};
    table[id1] = 100;
    table[child_id] = 200;
    let lookup_copied = table[copied];
    let lookup_id4 = table[id4];
    let lookup_child = table[child_id];

    let s = string.from(id1);
    let str_ok = s.starts_with("TaskId(") && s.ends_with(")");

    `${id1 == id2}/${id1 == id3}/${id1 == id4}/${id1 != child_id}/${copy_eq}/${lookup_copied}/${lookup_id4}/${lookup_child}/${str_ok}`
}

test "TaskId.current() is stable on a task, distinct across spawns, hashable, and deep_copy equal" {
    assert.equal(
        task_id_stable_across_await_sleep_and_helpers(),
        "true/true/true/true/true/100/100/200/true",
    )
}

function task_id_never_reused_across_many_spawns() -> int {
    let seen: map<baml.spawn.TaskId, bool> = {};
    seen[baml.spawn.TaskId.current()] = true;
    let i = 0;
    while (i < 1000) {
        let cid = await spawn { baml.spawn.TaskId.current() };
        seen[cid] = true;
        i += 1;
    }
    seen.length()
}

test "TaskId is never reused across 1,000 short-lived spawns" {
    assert.equal(task_id_never_reused_across_many_spawns(), 1001)
}

// Fail-fast actor self-send guard pattern from the BEP.
class SingleConsumerInbox {
    ch: baml.sync.Channel<string>,
    _consumer: baml.spawn.TaskId?,

    function new() -> SingleConsumerInbox {
        SingleConsumerInbox {
            ch: baml.sync.Channel.bounded(4),
            _consumer: null,
        }
    }

    function send(self, msg: string) -> void throws baml.sync.ChannelClosed {
        let caller = baml.spawn.TaskId.current();
        if (self._consumer == caller) {
            baml.sys.panic("consumer task must not blocking-send to its own inbox");
        }
        self.ch.send(msg);
    }

    function recv(self) -> string throws baml.sync.ChannelClosed {
        if (self._consumer == null) {
            self._consumer = baml.spawn.TaskId.current();
        }
        self.ch.recv()
    }
}

function actor_self_send_guard_fires_immediately() -> string {
    let inbox = SingleConsumerInbox.new();
    let actor = spawn {
        let first = inbox.recv();
        let caught = "no_panic";
        let _ = (inbox.send("self-send") catch (e) {
            baml.panics.UserPanic => {
                caught = "guarded";
            },
            baml.sync.ChannelClosed => {
                caught = "closed";
            },
        });
        `${first}:${caught}`
    };

    // Wait briefly for actor to start, send from producer (different TaskId -> allowed).
    baml.sys.sleep(baml.time.Duration.from_milliseconds(5));
    inbox.send("hello");
    await actor
}

test "fail-fast actor self-send guard using TaskId.current()" {
    assert.equal(actor_self_send_guard_fires_immediately(), "hello:guarded")
}
