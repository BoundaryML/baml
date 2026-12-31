// ownership: checked
//
// What a closure or a task owns ends with it, or in it.

class Kept {
    id: int

    function finish(own self) -> int {
        self.id
    }

    implements baml.Drop {
        function drop(last self) -> void throws never {
            note(self.id);
        }
    }
}

class Fails {
    id: int
}

function kept(id: int) -> Kept {
    Kept { id: id }
}

function take_kept(own k: Kept) -> void {
}

function run_once(own f: once () -> int) -> int {
    f()
}

function call_twice(f: () -> int) -> int {
    f() + f()
}

test "a closure that only looks keeps what it owns" {
    own x = kept(10001);
    own show = () -> int |own x| { x.id };
    assert.equal(show(), 10001);
    assert.equal(call_twice(show), 20002);
    assert.equal(ended(10000), []);
    drop show;
    assert.equal(ended(10000), [1]);
}

test "a closure that is never called" {
    {
        own x = kept(10101);
        own y = kept(10102);
        own finish = () -> void |own x, own y| { take_kept(own x); };
        assert.equal(ended(10100), []);
    }
    assert.equal(ended(10100).length(), 2);
}

test "a closure that gives away" {
    own x = kept(10201);
    own y = kept(10202);
    own finish = () -> int |own x, own y| {
        take_kept(own x);
        note(10203);
        y.id
    };
    assert.equal(finish(), 10202);
    assert.equal(ended(10200), [1, 3, 2]);
}

test "a closure that hands back what it owned" {
    own x = kept(10301);
    own give = () -> Kept |own x| { x };
    own back = give();
    assert.equal(ended(10300), []);
    assert.equal(back.id, 10301);
    drop back;
    assert.equal(ended(10300), [1]);
}

test "a looking closure where one call is asked for" {
    own x = kept(10401);
    own show = () -> int |own x| { x.id };
    assert.equal(run_once(own show), 10401);
    assert.equal(ended(10400), [1]);
    own y = kept(10402);
    assert.equal(run_once(() -> int |own y| { y.id }), 10402);
    assert.equal(ended(10400), [1, 2]);
}

test "a closure that borrows ends nothing" {
    own x = kept(10501);
    {
        borrow show = () -> int { x.id };
        assert.equal(show(), 10501);
    }
    [1].for_each((n) -> { x.id + n; });
    assert.equal(ended(10500), []);
}

test "a closure in a closure" {
    own x = kept(10601);
    own outer = () -> int |own x| {
        own inner = () -> int |own x| { x.id };
        inner() + 1
    };
    assert.equal(ended(10600), []);
    assert.equal(outer(), 10602);
    assert.equal(ended(10600), [1]);
}

test "a closure in a list and in an object" {
    own x = kept(10701);
    own y = kept(10702);
    own fs: (() -> int throws never)[] = [() -> int |own x| { x.id }, () -> int |own y| { y.id }];
    assert.equal(fs[1](), 10702);
    drop fs;
    assert.equal(ended(10700), [1, 2]);
}

test "a method that uses up its object, as a value" {
    own x = kept(10801);
    own f = x.finish;
    assert.equal(ended(10800), []);
    assert.equal(f(), 10801);
    assert.equal(ended(10800), [1]);
    {
        own y = kept(10802);
        own g = y.finish;
    }
    assert.equal(ended(10800), [1, 2]);
    own z = kept(10803);
    z.finish;
    assert.equal(ended(10800), [1, 2, 3]);
    own w = kept(10804);
    assert.equal(run_once(w.finish), 10804);
    assert.equal(ended(10800), [1, 2, 3, 4]);
}

test "a number is copied in" {
    own n = 1;
    own f = () -> int { n };
    n = 2;
    assert.equal(f(), 1);
    assert.equal(n, 2);
}

test "a task ends what it owns" {
    own x = kept(10901);
    own y = kept(10902);
    scope {
        own job = spawn |own x, own y| {
            take_kept(own x);
            note(10903);
            y.id
        };
        assert.equal(await job, 10902);
        assert.equal(ended(10900), [1, 3, 2]);
    }
    assert.equal(ended(10900), [1, 3, 2]);
}

test "a task per element" {
    scope {
        for (own x in [kept(11001), kept(11002), kept(11003)]) {
            spawn |own x| { x.id };
        }
    }
    assert.equal(ended(11000).length(), 3);
}

test "a task that fails" {
    own x = kept(11101);
    {
        scope {
            spawn |own x| {
                if (x.id > 0) {
                    throw Fails { id: x.id };
                }
            };
        }
    } catch (e) {
        Fails => assert.equal(ended(11100), [1])
    };
    assert.equal(ended(11100), [1]);
}

test "a task that never starts" {
    own x = kept(11201);
    own token = baml.spawn.CancelToken.new();
    token.cancel();
    scope {
        spawn with token |own x| { note(11209); x.id };
    }
    assert.equal(ended(11200), [1]);
}

test "a result that nobody awaits" {
    scope {
        own job = spawn { kept(11301) };
        spawn { kept(11302) };
    }
    assert.equal(ended(11300).length(), 2);
}

test "a result that somebody awaits" {
    own out: Kept[] = [];
    scope {
        own job = spawn { kept(11401) };
        out.push(await job);
    }
    assert.equal(ended(11400), []);
    drop out;
    assert.equal(ended(11400), [1]);
}

test "a task that uses a number that changes" {
    own n = 1;
    own seen: int[] = [];
    scope {
        own job = spawn { n };
        n = 2;
        seen.push(await job);
    }
    assert.equal(seen, [1]);
}

interface Finishes {
    function finish(own self, n: int) -> int throws never
}

class Job {
    kept: Kept

    implements Finishes {
        function finish(own self, n: int) -> int throws never {
            self.kept.id + n
        }
    }
}

test "a method of an interface that uses up its object, as a value" {
    own job = Job { kept: kept(11501) };
    own some = job.upcast<Finishes>();
    own f = some.finish;
    assert.equal(ended(11500), []);
    assert.equal(f(2), 11503);
    assert.equal(ended(11500), [1]);
    {
        own other = Job { kept: kept(11502) };
        own g = other.finish;
        assert.equal(g(1), 11503);
    }
    assert.equal(ended(11500), [1, 2]);
    {
        own third = Job { kept: kept(11503) };
        own h = third.finish;
    }
    assert.equal(ended(11500), [1, 2, 3]);
}

function holds<T>(own value: T) -> once () -> T throws never {
    () -> T throws never |own value| { value }
}

test "a closure that owns a value of any type" {
    own f = holds(kept(11601));
    assert.equal(ended(11600), []);
    drop f;
    assert.equal(ended(11600), [1]);
    own g = holds(kept(11602));
    own back = g();
    assert.equal(ended(11600), [1]);
    assert.equal(back.id, 11602);
    own h = holds([kept(11603), kept(11604)]);
    drop h;
    assert.equal(ended(11600), [1, 3, 4]);
}

test "a future that ends before its task" {
    scope {
        {
            own job = spawn {
                baml.sys.sleep(baml.time.Duration.from_milliseconds(20));
                kept(11701)
            };
        }
        assert.equal(ended(11700), []);
    }
    assert.equal(ended(11700), [1]);
}

test "a closure that is owned on some paths" {
    for (own i in [1, 2]) {
        own x = kept(11800 + i);
        if (i == 1) {
            own f = () -> int |own x| { x.id };
            f();
        }
    }
    assert.equal(ended(11800), [1, 2]);
}

test "a closure that fails" {
    own x = kept(11901);
    own y = kept(11902);
    own f = () -> int throws Fails |own x, own y| {
        take_kept(own x);
        throw Fails { id: y.id };
    };
    f() catch (e) {
        Fails => assert.equal(e.id, 11902)
    };
    assert.equal(ended(11900), [1, 2]);
}

test "a result of a collected future" {
    scope {
        own job = spawn { kept(12001) };
        baml.sys.sleep(baml.time.Duration.from_milliseconds(20));
        own jobs = [job];
        own r = await baml.future.all(own jobs);
        assert.equal(ended(12000), []);
        assert.equal(r[0].id, 12001);
    }
    assert.equal(ended(12000), [1]);
}

test "a task that is cancelled while it waits for a result" {
    scope {
        own job = spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(40));
            kept(12101)
        };
        own waiter = spawn |own job| {
            own k = await job;
            k.id
        };
        baml.sys.sleep(baml.time.Duration.from_milliseconds(10));
        own _ = waiter.cancel();
    }
    assert.equal(ended(12100), [1]);
}

test "a value that isn't named" {
    own _ = kept(12201);
    assert.equal(ended(12200), [1]);
    own x = kept(12202);
    own _ = x;
    assert.equal(ended(12200), [1]);
}
