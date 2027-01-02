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

class TwoTickets {
    a: Ticket,
    b: Ticket,
}

function run_case() -> string throws never {
    own ev = baml.sync.Mutex.new<string[]>([]);

    // 9b. Spread-move overwritten `Drop` field drops ONCE right at spread literal!
    {
        own pair = TwoTickets {
            a: Ticket {
                id: 1,
                events: ev.clone(),
            },
            b: Ticket {
                id: 2,
                events: ev.clone(),
            },
        };
        own pair2 = TwoTickets {
            ...pair,
            a: Ticket {
                id: 3,
                events: ev.clone(),
            },
        };
        ev.with((xs) -> {
            xs.push(`after_spread:${pair2.a.id},${pair2.b.id}`);
        });
    }
    ev.with((xs) -> {
        xs.push("after_9b");
    });

    // 9c. `own` destructuring drops omitted struct field, wildcarded tuple elem, and unnamed `..` rest!
    {
        own TwoTickets { a } = TwoTickets {
            a: Ticket {
                id: 10,
                events: ev.clone(),
            },
            b: Ticket {
                id: 11,
                events: ev.clone(),
            },
        };
        ev.with((xs) -> {
            xs.push(`struct:${a.id}`);
        });

        own (own x, _) = (
            Ticket {
                id: 12,
                events: ev.clone(),
            },
            Ticket {
                id: 13,
                events: ev.clone(),
            },
        );
        ev.with((xs) -> {
            xs.push(`tup:${x.id}`);
        });

        match (
            own [
                Ticket {
                    id: 14,
                    events: ev.clone(),
                },
                Ticket {
                    id: 15,
                    events: ev.clone(),
                },
                Ticket {
                    id: 16,
                    events: ev.clone(),
                },
            ]
        ) {
            [own first, ..] => {
                ev.with((xs) -> {
                    xs.push(`arr:${first.id}`);
                });
            },
            _ => {},
        }
    }

    ev.with((xs) -> { xs.join(",") })
}

test "spread_overwrite_and_own_destructuring_drops" {
    assert.equal(
        run_case(),
        "t:1,after_spread:3,2,t:3,t:2,after_9b,t:11,struct:10,t:13,tup:12,t:15,t:16,arr:14,t:14,t:12,t:10",
    )
}
