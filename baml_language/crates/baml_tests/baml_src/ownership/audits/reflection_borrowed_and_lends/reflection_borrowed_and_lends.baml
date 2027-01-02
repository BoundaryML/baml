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
    val: Ticket,
}

global EVENTS: baml.sync.Mutex<string[]> = baml.sync.Mutex.new<string[]>([]);
global G: Ticket = Ticket {
    id: 99,
    events: EVENTS.clone(),
};

function local_name(name: string) -> string throws never {
    "ownership.audits.reflection_borrowed_and_lends." + name
}

function run_case() -> string throws reflect.errors.NotFound | reflect.errors.TypeMismatch {
    EVENTS.with((xs) -> {
        xs.clear();
    });
    own pkg = reflect.Package.current();

    // 3a. `get_global` returns BORROWED=1 and must NEVER drop `G`!
    borrow g = pkg.get_global<Ticket>(local_name("G"));
    own g_owned = reflect.is_owned(g);
    own g_id = g.id;
    // After NLL end of `g`, `G` must NOT be dropped and reading `G.id` still equals 99!
    own g_after_log = EVENTS.with((xs) -> { xs.join(",") });
    own g_still = G.id;

    // 3b. `AnyClass.get` returns BORROWED=1 and must NOT double-drop `box.val`!
    own v_owned = true;
    own v_id = 0;
    own box_still = 0;
    {
        own bx = Box {
            val: Ticket {
                id: 1,
                events: EVENTS.clone(),
            },
        };
        borrow ac: reflect.AnyClass = bx;
        borrow v = ac.get<Ticket>("val");
        v_owned = reflect.is_owned(v);
        v_id = v.id;
        // After NLL end of `v` & `ac`, `bx.val.id == 1` still alive!
        box_still = bx.val.id;
        EVENTS.with((xs) -> {
            xs.push("before_box_end");
        });
    }
    EVENTS.with((xs) -> {
        xs.push("after_box_end");
    });

    own trace = EVENTS.with((xs) -> { xs.join(",") });
    `${g_owned},${g_id},${g_after_log == ""},${g_still}|${v_owned},${v_id},${box_still}|${trace}`
}

test "reflection_borrowed_and_lends" {
    assert.equal(
        run_case(),
        "false,99,true,99|false,1,1|before_box_end,t:1,after_box_end",
    )
}
