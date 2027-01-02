class Holder {
    mut data: int[],
    events: baml.sync.Mutex<string[]>,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.data.clear();
            self.events.with((ev) -> {
                ev.push("drop_holder");
            });
        }
    }
}

function make_holder(ev: baml.sync.Mutex<string[]>) -> Holder lends { ev } throws never {
    borrow h = Holder {
        data: [1, 2, 3],
        events: ev.clone(),
    };
    lend h;
}

function run_case() -> string throws never {
    own ev = baml.sync.Mutex.new<string[]>([]);
    borrow d = make_holder(ev).data;
    // `Holder.drop` MUST NOT have run yet, so `d` is still `[1, 2, 3]`!
    own seen = `${d.length()}:${d[0]},${d[1]},${d[2]}`;
    // `Holder.drop` MUST run ONCE right after `d`'s last use above (BEFORE `after_d`)!
    ev.with((xs) -> {
        xs.push("after_d");
    });
    own trace = ev.with((xs) -> { xs.join(",") });
    `${seen}|${trace}`
}

test "projected_unnamed_lends_temp" {
    assert.equal(run_case(), "3:1,2,3|drop_holder,after_d")
}
