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

interface Counter {
    mut count: int,
}

class Tally {
    mut count: int,
    implements Counter {}
}

function set_count(mut c: Counter, n: int) -> void throws never {
    c.count = n;
}

function forward_shared_sem(sem: baml.sync.Semaphore, f: () -> int throws never) -> int
    throws never
{
    sem.with(f)
}

function forward_mut_sem(sem: baml.sync.Semaphore, mut f: mut () -> int throws never) -> int
    throws never
{
    sem.with(f)
}

function forward_shared_mtx(m: baml.sync.Mutex<int>, f: (mut int) -> int throws never) -> int
    throws never
{
    m.with(f)
}

function forward_mut_mtx(m: baml.sync.Mutex<int>, mut f: mut (mut int) -> int throws never) -> int
    throws never
{
    m.with(f)
}

function throw_before_call(f: once () -> int throws never, fail: bool) -> int throws string {
    if (fail) {
        throw "early";
    }
    f()
}

function run_case() -> string throws baml.errors.InvalidArgument {
    own ev = baml.sync.Mutex.new<string[]>([]);
    own sem = baml.sync.Semaphore.new(1);
    own base = 10;
    own r1 = forward_shared_sem(sem, () -> int throws never { base + 5 });

    own hits = 0;
    borrow mut inc_hits = () -> int throws never |mut hits| {
        hits += 1;
        hits
    };
    own r2 = forward_mut_sem(sem, mut inc_hits);
    own r3 = forward_mut_sem(sem, mut inc_hits);

    own mtx = baml.sync.Mutex.new(100);
    own r4 = forward_shared_mtx(mtx, (mut v: int) -> int throws never {
        v += 7;
        v
    });
    own bonus = 0;
    borrow mut add_bonus = (mut v: int) -> int throws never |mut bonus| {
        bonus += 3;
        v += bonus;
        v
    };
    own r5 = forward_mut_mtx(mtx, mut add_bonus);

    own tally: Counter = Tally { count: 0 };
    set_count(mut tally, 42);

    // Non-escaping `once` capturing owned `Ticket(7)` passed to function that throws before invoking it.
    own caught = {
        own t = Ticket {
            id: 7,
            events: ev.clone(),
        };
        own v = throw_before_call(() -> int throws never |own t| { t.id }, true);
        v.to_string()
    } catch (e) {
        borrow s: string => s,
    };
    ev.with((xs) -> {
        xs.push(`after:${caught}`);
    });

    `${r1}:${r2}:${r3}:${r4}:${r5}:${tally.count}|${ev.with((xs) -> { xs.join(",") })}`
}

test "bound_methods_virtual_fields_and_once_closures" {
    assert.equal(run_case(), "15:1:2:107:110:42|t:7,after:early")
}
