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

function run_case() -> string throws reflect.errors.InvalidArgument {
    own ev = baml.sync.Mutex.new<string[]>([]);

    // Success path
    {
        own xs: unknown[] = [
            Ticket {
                id: 1,
                events: ev.clone(),
            },
            42,
        ];
        own tup = reflect.Tuple.instantiate<(Ticket, int)>(own xs);
        ev.with((log) -> {
            log.push(`ok:${tup.0.id}:${tup.1}`);
        });
    }
    ev.with((log) -> {
        log.push("after_ok");
    });

    // Error path 1: wrong element type
    own bad_type: unknown[] = [
        Ticket {
            id: 2,
            events: ev.clone(),
        },
        "not-an-int",
    ];
    own e1 = {
        own _tup = reflect.Tuple.instantiate<(Ticket, int)>(own bad_type);
        "unexpected"
    } catch (e) {
        borrow _: reflect.errors.InvalidArgument => "bad_type",
    };
    ev.with((log) -> {
        log.push(`after_e1:${e1}`);
    });

    // Error path 2: wrong arity
    own bad_arity: unknown[] = [
        Ticket {
            id: 3,
            events: ev.clone(),
        },
    ];
    own e2 = {
        own _tup = reflect.Tuple.instantiate<(Ticket, int)>(own bad_arity);
        "unexpected"
    } catch (e) {
        borrow _: reflect.errors.InvalidArgument => "bad_arity",
    };
    ev.with((log) -> {
        log.push(`after_e2:${e2}`);
    });

    ev.with((log) -> { log.join(",") })
}

test "reflect_tuple_instantiate_own_and_error" {
    assert.equal(
        run_case(),
        "ok:1:42,t:1,after_ok,t:2,after_e1:bad_type,t:3,after_e2:bad_arity",
    )
}
