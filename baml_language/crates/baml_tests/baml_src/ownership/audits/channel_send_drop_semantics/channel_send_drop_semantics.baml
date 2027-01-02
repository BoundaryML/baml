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

function run_case() -> string {
    own ev = baml.sync.Mutex.new<string[]>([]);

    // 1. Successful send over Channel: MUST NOT drop on send, MUST drop ONCE after receiver finishes.
    own got_id = 0;
    {
        own ch = baml.sync.Channel.new<Ticket>();
        own tx = ch.sender();
        tx.send(own Ticket {
            id: 1,
            events: ev.clone(),
        });
        ev.with((xs) -> {
            xs.push("after_send");
        });
        own got = await ch.receive();
        got_id = got.id;
        ev.with((xs) -> {
            xs.push(`got:${got.id}`);
        });
    }
    ev.with((xs) -> {
        xs.push("after_recv_scope");
    });

    // 2. Failed `try_send` on full bounded channel: Ticket(2) stays in buffer until drained,
    //    Ticket(3) drops ONCE on ChannelFull, Ticket(4) drops ONCE on Timeout.
    own err_full = "";
    own err_timeout = "";
    {
        own bch = baml.sync.Channel.bounded<Ticket>(1);
        bch.try_send(own Ticket {
            id: 2,
            events: ev.clone(),
        });
        err_full = {
            bch.try_send(own Ticket {
                id: 3,
                events: ev.clone(),
            });
            "ok"
        } catch (e) {
            baml.sync.ChannelFull => "full",
            _ => "other",
        };
        ev.with((xs) -> {
            xs.push("after_full");
        });
        err_timeout = {
            bch.send_timeout(
                own Ticket {
                    id: 4,
                    events: ev.clone(),
                },
                baml.time.Duration.from_milliseconds(1),
            );
            "ok"
        } catch (e) {
            baml.errors.Timeout => "timeout",
            _ => "other",
        };
        ev.with((xs) -> {
            xs.push("after_timeout");
        });
        // Drain Ticket(2) so verify-drops confirms zero leaked Tickets.
        own drained = bch.recv();
        ev.with((xs) -> {
            xs.push(`drained:${drained.id}`);
        });
    }

    // 3. Failed `send` on closed channel: Ticket(5) drops ONCE on ChannelClosed.
    own err_closed = "";
    {
        own cch = baml.sync.Channel.new<Ticket>();
        cch.close();
        err_closed = {
            cch.send(own Ticket {
                id: 5,
                events: ev.clone(),
            });
            "ok"
        } catch (e) {
            baml.sync.ChannelClosed => "closed",
        };
        ev.with((xs) -> {
            xs.push("after_closed");
        });
    }

    own trace = ev.with((xs) -> { xs.join(",") });
    `${got_id}|${err_full}|${err_timeout}|${err_closed}|${trace}`
}

test "channel_send_drop_semantics" {
    assert.equal(
        run_case(),
        "1|full|timeout|closed|after_send,got:1,t:1,after_recv_scope,t:3,after_full,t:4,after_timeout,drained:2,t:2,t:5,after_closed",
    )
}
