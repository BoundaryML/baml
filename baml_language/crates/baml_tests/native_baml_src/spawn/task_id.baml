// Tests for `baml.spawn.TaskId` (`TaskId.current()`).

function task_id_helper() -> baml.spawn.TaskId {
    baml.spawn.TaskId.current()
}

function task_id_stable_across_await_sleep_and_helpers() -> string {
    own id1 = baml.spawn.TaskId.current();
    own id2 = task_id_helper();
    baml.sys.sleep(baml.time.Duration.from_milliseconds(5));
    own id3 = baml.spawn.TaskId.current();
    own id3_eq = id1 == id3;
    own (child_id, child_id2) = scope {
        await spawn { (baml.spawn.TaskId.current(), baml.spawn.TaskId.current()) }
    };
    own id4 = baml.spawn.TaskId.current();

    own id5 = baml.spawn.TaskId.current();
    own copy_eq = id5 == id1;

    // Map key hashing & equality consistency.
    own table: map<baml.spawn.TaskId, int> = {};
    table[id3] = 100;
    table[child_id2] = 200;
    own lookup_copied = table[id5];
    own lookup_id4 = table[id4];
    own lookup_child = table[child_id];

    own s = string.from(id1);
    own str_ok = s.starts_with("TaskId(") && s.ends_with(")");

    `${id1 == id2}/${id3_eq}/${id1 == id4}/${id1 != child_id}/${copy_eq}/${lookup_copied}/${lookup_id4}/${lookup_child}/${str_ok}`
}

test "TaskId.current() is stable on a task, distinct across spawns, hashable, and deep_copy equal" {
    assert.equal(
        task_id_stable_across_await_sleep_and_helpers(),
        "true/true/true/true/true/100/100/200/true",
    )
}

function task_id_never_reused_across_many_spawns() -> int {
    own seen: map<baml.spawn.TaskId, bool> = {};
    seen[baml.spawn.TaskId.current()] = true;
    own i = 0;
    while (i < 1000) {
        own cid = scope { await spawn { baml.spawn.TaskId.current() } };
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
    _consumer: baml.sync.Mutex<baml.spawn.TaskId?>,

    function new() -> SingleConsumerInbox {
        SingleConsumerInbox {
            ch: baml.sync.Channel.bounded(4),
            _consumer: baml.sync.Mutex.new<baml.spawn.TaskId?>(null),
        }
    }

    function send(self, msg: string) -> void throws baml.sync.ChannelClosed {
        own caller = baml.spawn.TaskId.current();
        own is_self = self._consumer.with((consumer) -> { consumer == caller });
        if (is_self) {
            baml.sys.panic("consumer task must not blocking-send to its own inbox");
        }
        self.ch.send(msg);
    }

    function recv(self) -> string throws baml.sync.ChannelClosed {
        self._consumer.with((consumer) -> {
            if (consumer == null) {
                consumer = baml.spawn.TaskId.current();
            }
        });
        self.ch.recv()
    }
}

function actor_self_send_guard_fires_immediately() -> string {
    own inbox = SingleConsumerInbox.new();
    scope {
        own actor = spawn {
            own first = inbox.recv();
            own caught = "no_panic";
            own _ = (inbox.send("self-send") catch (e) {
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
}

test "fail-fast actor self-send guard using TaskId.current()" {
    assert.equal(actor_self_send_guard_fires_immediately(), "hello:guarded")
}
