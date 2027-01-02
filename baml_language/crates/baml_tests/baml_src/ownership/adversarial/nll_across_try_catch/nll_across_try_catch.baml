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

class Holder {
    ticket: Ticket,
    events: baml.sync.Mutex<string[]>,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push(`h:${self.ticket.id}`);
            });
        }
    }
}

function make_holder(id: int, ev: baml.sync.Mutex<string[]>) -> Holder lends { ev } throws never {
    borrow h = Holder {
        ticket: own Ticket {
            id: id,
            events: ev.clone(),
        },
        events: ev.clone(),
    };
    lend h;
}

function may_fail_slice(xs: int[], fail: bool) -> int throws string {
    if (fail) {
        throw "boom";
    }
    xs.length()
}

function may_fail_holder(h: Holder, fail: bool) -> int throws string {
    if (fail) {
        throw "holder-boom";
    }
    h.ticket.id
}

function run_holder_case(id: int, fail: bool, ev: baml.sync.Mutex<string[]>) -> string
    throws never
{
    own owner = [1, 2];
    borrow b = owner;
    borrow h = make_holder(id, ev);
    own res = {
        own n = may_fail_slice(b, false);
        own tid = may_fail_holder(h, fail);
        `${n}:${tid}`
    } catch (e) {
        borrow s: string => {
            // `b` is not used in catch, so mutating `owner` here MUST compile and work!
            owner.push(99);
            `caught:${s}:${owner.length()}`
        },
    };
    ev.with((xs) -> {
        xs.push(`after:${id}:${res}`);
    });
    res
}

function run_case() -> string throws never {
    own ev = baml.sync.Mutex.new<string[]>([]);
    own r1 = run_holder_case(1, false, ev);
    own r2 = run_holder_case(2, true, ev);
    `${r1}|${r2}|${ev.with((xs) -> { xs.join(",") })}`
}

test "nll_across_try_catch" {
    assert.equal(
        run_case(),
        "2:1|caught:holder-boom:3|h:1,t:1,after:1:2:1,h:2,t:2,after:2:caught:holder-boom:3",
    )
}
