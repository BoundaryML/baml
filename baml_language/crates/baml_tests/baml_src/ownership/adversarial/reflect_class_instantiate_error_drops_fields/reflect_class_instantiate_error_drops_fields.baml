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

class Box {
    t: Ticket,
    count: int,
}

function run_case() -> string throws never {
    own ev = baml.sync.Mutex.new<string[]>([]);

    // 12a. Wrong field type throws InvalidArgument and drops Ticket(1) once!
    own bad_type: map<string, unknown> = {
        "t": Ticket {
            id: 1,
            events: ev.clone(),
        },
        "count": "not-an-int",
    };
    own e1 = {
        own _b = reflect.Class.instantiate<Box>(own bad_type);
        "unexpected"
    } catch (e) {
        borrow _: reflect.errors.InvalidArgument => "bad_type",
    };
    ev.with((xs) -> {
        xs.push(`after_e1:${e1}`);
    });

    // 12b. Missing required field throws InvalidArgument and drops Ticket(2) once!
    own missing: map<string, unknown> = {
        "t": Ticket {
            id: 2,
            events: ev.clone(),
        },
    };
    own e2 = {
        own _b = reflect.Class.instantiate<Box>(own missing);
        "unexpected"
    } catch (e) {
        borrow _: reflect.errors.InvalidArgument => "missing",
    };
    ev.with((xs) -> {
        xs.push(`after_e2:${e2}`);
    });

    ev.with((xs) -> { xs.join(",") })
}

test "reflect_class_instantiate_error_drops_fields" {
    assert.equal(run_case(), "t:1,after_e1:bad_type,t:2,after_e2:missing")
}
