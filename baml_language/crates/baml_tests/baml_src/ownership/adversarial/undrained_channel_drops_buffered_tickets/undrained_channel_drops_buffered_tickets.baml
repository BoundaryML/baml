class Ticket {
    id: int,
    events: baml.sync.Mutex<string[]>,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push(`t:${self.id}`);
            });
        }
    }
}

function run_case() -> string throws baml.errors.InvalidArgument | baml.sync.ChannelClosed {
    own ev = baml.sync.Mutex.new<string[]>([]);

    // 11a. Single handle: dropping undrained channel drops buffered Tickets immediately!
    {
        own ch = baml.sync.Channel.bounded<Ticket>(4);
        ch.send(own Ticket {
            id: 1,
            events: ev.clone(),
        });
        ch.send(own Ticket {
            id: 2,
            events: ev.clone(),
        });
        ev.with((xs) -> {
            xs.push("before_drop_ch1");
        });
        drop ch;
        ev.with((xs) -> {
            xs.push("after_drop_ch1");
        });
    }

    // 11b. Cloned Sender handle: buffered items drop ONLY when the last handle drops!
    {
        own ch2 = baml.sync.Channel.bounded<Ticket>(4);
        own tx = ch2.sender();
        tx.send(own Ticket {
            id: 10,
            events: ev.clone(),
        });
        tx.send(own Ticket {
            id: 11,
            events: ev.clone(),
        });
        ev.with((xs) -> {
            xs.push("before_drop_ch2");
        });
        drop ch2;
        ev.with((xs) -> {
            xs.push("after_drop_ch2");
        });
        drop tx;
        ev.with((xs) -> {
            xs.push("after_drop_tx");
        });
    }

    ev.with((xs) -> { xs.join(",") })
}

test "undrained_channel_drops_buffered_tickets" {
    assert.equal(
        run_case(),
        "before_drop_ch1,t:1,t:2,after_drop_ch1,before_drop_ch2,after_drop_ch2,t:10,t:11,after_drop_tx",
    )
}
