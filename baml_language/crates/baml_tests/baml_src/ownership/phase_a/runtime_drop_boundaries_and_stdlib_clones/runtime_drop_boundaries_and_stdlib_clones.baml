global json_drops = baml.sync.Mutex.new<string[]>([]);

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

class JsonItem {
    id: int,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            json_drops.with((ev) -> {
                ev.push(`ji:${self.id}`);
            });
        }
    }
}

class JsonBox {
    first: JsonItem,
    count: int,
}

function run_case() -> string
    throws baml.url.Error | baml.sync.ChannelClosed | baml.errors.InvalidArgument
{
    json_drops.with((xs) -> {
        xs.clear();
    });
    own ev = baml.sync.Mutex.new<string[]>([]);

    // 4a. Dropping an un-awaited pending `Future<Ticket, never>` drops `Ticket(99)` when task settles.
    scope {
        own gate = baml.sync.Channel.new<int>();
        own gate_tx = gate.sender();
        own ev_bg = ev.clone();
        own fut: baml.future.Future<Ticket, never> = spawn |own gate, own ev_bg| {
            own _ = gate.recv() catch (_) {
                _ => 0,
            };
            Ticket {
                id: 99,
                events: own ev_bg,
            }
        };
        drop fut;
        gate_tx.send(1);
    }
    ev.with((xs) -> {
        xs.push("after_fut");
    });

    // 4b. Stdlib `baml.Clone` impls on `reflect.Package`, `baml.url.Url`, and `baml.spawn.TaskId`.
    own pkg = reflect.Package.current();
    own pkg_c = pkg.clone();
    own u = baml.url.parse("https://example.com");
    own u_c = u.clone();
    own tid = baml.spawn.TaskId.current();
    own tid_c = tid.clone();
    own clones_ok = `${u_c.to_string()}:${tid == tid_c}:${pkg.to_string() == pkg_c.to_string()}`;

    // 4c. `baml.json.decode` partial failure on struct and array drops already-built items cleanly.
    own e_struct = {
        own _b = baml.json.decode<JsonBox>(`{"first": {"id": 1}, "count": "bad"}`);
        "ok"
    } catch (e) {
        borrow _: baml.json.DecodeError => "struct_err",
        borrow _: baml.json.ParseError => "parse_err",
    };
    own e_arr = {
        own _a = baml.json.decode<JsonItem[]>(`[{"id": 2}, {"id": 3}, {"id": "bad"}]`);
        "ok"
    } catch (e) {
        borrow _: baml.json.DecodeError => "arr_err",
        borrow _: baml.json.ParseError => "parse_err",
    };

    // 4d. Array overwrite (`arr[i] = ...`), `insert`, `splice`, `clear`, and `map.set` with `Drop` items.
    {
        own arr: Ticket[] = [
            Ticket {
                id: 1,
                events: ev.clone(),
            },
            Ticket {
                id: 2,
                events: ev.clone(),
            },
            Ticket {
                id: 3,
                events: ev.clone(),
            },
        ];
        arr[0] = Ticket {
            id: 4,
            events: ev.clone(),
        };
        own _ = arr.insert(
            own Ticket {
                id: 5,
                events: ev.clone(),
            },
            1,
        );
        // Out-of-bounds insert throws InvalidArgument and drops Ticket(6) cleanly.
        own _ = arr.insert(
            own Ticket {
                id: 6,
                events: ev.clone(),
            },
            99,
        ) catch (e) {
            borrow _: baml.errors.InvalidArgument => 0,
        };
        // Splice replaces indices [1, 3) (`Ticket(5)`, `Ticket(2)`) with `Ticket(7)`.
        own _ = arr.splice(1, 2, own [
            Ticket {
                id: 7,
                events: ev.clone(),
            },
        ]);
        // Clear drops remaining elements (`Ticket(4)`, `Ticket(7)`, `Ticket(3)`).
        own _ = arr.clear();
        ev.with((xs) -> {
            xs.push(`len:${arr.length()}`);
        });
    }
    {
        own m: map<string, Ticket> = {};
        own _ = m.set("k", own Ticket {
            id: 8,
            events: ev.clone(),
        });
        own prev = m.set("k", own Ticket {
            id: 9,
            events: ev.clone(),
        });
        drop prev;
        ev.with((xs) -> {
            xs.push(`mk:${m["k"].id}`);
        });
    }

    own jd = json_drops.with((xs) -> { xs.join(",") });
    `${clones_ok}|${e_struct}:${e_arr}:${jd}|${ev.with((xs) -> { xs.join(",") })}`
}

test "runtime_drop_boundaries_and_stdlib_clones" {
    assert.equal(
        run_case(),
        "https://example.com/:true:true|struct_err:arr_err:ji:1,ji:2,ji:3|t:99,after_fut,t:1,t:6,t:5,t:2,t:4,t:7,t:3,len:0,t:8,mk:9,t:9",
    )
}
