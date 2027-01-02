class Data {
    mut val: int,
}

class Holder {
    mut data: Data,
    events: baml.sync.Mutex<string[]>,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.data.val = -999;
            self.events.with((ev) -> {
                ev.push("drop_holder");
            });
        }
    }
}

function make_holder(ev: baml.sync.Mutex<string[]>) -> Holder lends { ev } throws never {
    borrow h = Holder {
        data: Data { val: 77 },
        events: ev.clone(),
    };
    lend h;
}

function get_data(h: Holder) -> Data lends { h } throws never {
    lend h.data;
}

function run_case() -> string throws never {
    own ev = baml.sync.Mutex.new<string[]>([]);
    borrow d = get_data(make_holder(ev));
    ev.with((xs) -> {
        xs.push(`read:${d.val}`);
    });
    // `Holder.drop` MUST run ONCE right after `d`'s last use above, BEFORE `after_d`!
    ev.with((xs) -> {
        xs.push("after_d");
    });
    ev.with((xs) -> { xs.join(",") })
}

test "chained_unnamed_lends_arg" {
    assert.equal(run_case(), "read:77,drop_holder,after_d")
}
