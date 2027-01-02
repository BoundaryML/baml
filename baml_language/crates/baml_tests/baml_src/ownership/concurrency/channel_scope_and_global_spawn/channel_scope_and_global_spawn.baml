function run_case() -> string throws baml.sync.ChannelClosed {
    // 1. Channel across `scope` + `spawn` using `inbox.sender()`, `tx.send(own ...)`, `await inbox.receive()`
    own inbox = baml.sync.Channel.new<int[]>();
    own tx = inbox.sender();
    own r1 = 0;
    scope {
        spawn |own tx| {
            own xs = [10, 20];
            tx.send(own xs);
        };
        own reply = await inbox.receive();
        r1 = reply[0] + reply[1];
    }

    // 2. Channel across `global_spawn` using `inbox.sender()`, `tx.send(own ...)`, `await inbox.receive()`
    own bg_inbox = baml.sync.Channel.new<int[]>();
    own bg_tx = bg_inbox.sender();
    own payload = [100, 200];
    global_spawn |own payload, own bg_tx| {
        bg_tx.send(own payload);
    };
    own bg_reply = await bg_inbox.receive();
    own r2 = bg_reply[0] + bg_reply[1];

    r1.to_string() + "|" + r2.to_string()
}

test "channel scope and global_spawn" {
    assert.equal(run_case(), "30|300")
}
