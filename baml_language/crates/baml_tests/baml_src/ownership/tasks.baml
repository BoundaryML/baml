// ownership: checked
//
// Tasks that look at, change and own what is around their scope.

class Depot {
    mut mugs: int[]
    mut lamps: int[]
    mut count: int

    function fill(mut self, n: int) -> void {
        scope {
            spawn |mut self.mugs| {
                nap(2);
                self.mugs.push(n);
            };
            spawn |mut self.lamps| {
                nap(1);
                self.lamps.push(n + 1);
            };
            spawn |mut self.count| {
                self.count += 2;
            };
        }
    }
}

class Lost {
    at: int
}

class Crate {
    id: int

    implements baml.Drop {
        function drop(last self) -> void throws never {
            note(self.id);
        }
    }
}

function nap(ms: int) -> void {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
}

function depot() -> Depot {
    Depot { mugs: [], lamps: [], count: 0 }
}

test "many tasks look at one list" {
    own list = [1, 2, 3, 4];
    own found: int[] = [];
    scope {
        own jobs: baml.future.Future<int, never>[] = [];
        for (own i in [0, 1, 2, 3]) {
            jobs.push(spawn {
                nap(4 - i);
                list[i] * list.length()
            });
        }
        for (own job in jobs) {
            found.push(await job);
        }
    }
    assert.equal(found, [4, 8, 12, 16]);
    list.push(5);
    assert.equal(list.length(), 5);
}

test "one task changes a number, a string and a list" {
    own n = 1;
    own text = "a";
    own list = [1];
    scope {
        spawn |mut n| {
            nap(1);
            n += 1;
            n *= 5;
        };
        spawn |mut text| { text += "b"; };
        spawn |mut list| {
            list.push(2);
            nap(1);
            list = [list.length()];
        };
    }
    assert.equal(n, 10);
    assert.equal(text, "ab");
    assert.equal(list, [2]);
}

test "two tasks change two fields" {
    own d = depot();
    scope {
        spawn |mut d.mugs| { d.mugs.push(1); };
        spawn |mut d.lamps| { d.lamps = [7]; };
        spawn |mut d.count| { d.count += 3; };
    }
    assert.equal(d.mugs, [1]);
    assert.equal(d.lamps, [7]);
    assert.equal(d.count, 3);
    d.fill(5);
    assert.equal(d.mugs, [1, 5]);
    assert.equal(d.lamps, [7, 6]);
    assert.equal(d.count, 5);
}

function in_parallel(mut a: int, mut b: int, by: int) -> int {
    scope {
        spawn |mut a| {
            nap(2);
            a += by;
        };
        spawn |mut b| { b *= by; };
    }
    a + b
}

test "a task changes a number the function was handed" {
    own list = [1, 2, 3];
    own d = depot();
    assert.equal(in_parallel(mut list[1], mut d.count, 10), 12);
    assert.equal(list, [1, 12, 3]);
    d.count = 4;
    own n = 1;
    in_parallel(mut n, mut d.count, 2);
    assert.equal([n, d.count], [3, 8]);
}

function raise(mut n: int) -> int lends mut { mut n } {
    defer { n *= 2; }
    lend n
}

test "a task changes what somebody lent" {
    own n = 1;
    {
        borrow mut x = raise(mut n);
        scope {
            spawn |mut x| {
                nap(1);
                x += 4;
            };
        }
        x += 1;
    }
    assert.equal(n, 12);
    own list = [1, 2];
    borrow mut last = list[1];
    scope {
        spawn |mut last| { last = 9; };
    }
    drop last;
    assert.equal(list, [1, 9]);
}

test "a loan inside a task" {
    own n = 3;
    scope {
        spawn |mut n| {
            {
                borrow mut x = raise(mut n);
                nap(1);
                x += 1;
            }
            n += 1;
        };
    }
    assert.equal(n, 9);
}

test "a scope in a task" {
    own list = [1, 2, 3];
    own total = 0;
    scope {
        spawn |mut total| {
            scope {
                own a = spawn { list[0] + list[1] };
                own b = spawn { list[2] };
                total = await a + await b;
            }
            total += 1;
        };
    }
    assert.equal(total, 7);
}

test "the error of a task leaves the scope and stops the others, whose changes stay" {
    own list = [1];
    own at = {
        scope {
            spawn |mut list| {
                defer { list.push(3); }
                list.push(2);
                nap(2000);
                list.push(9);
            };
            own job = spawn {
                nap(5);
                throw Lost { at: 4 };
            };
            await job;
        }
        0
    } catch (e) {
        Lost => e.at
    };
    assert.equal(at, 4);
    assert.equal(list, [1, 2, 3]);
}

test "an error in the scope itself" {
    own list = [1];
    {
        scope {
            spawn |mut list| {
                defer { list.push(3); }
                nap(2000);
            };
            nap(5);
            throw Lost { at: 1 };
        }
    } catch (e) {
        Lost => { list.push(4); }
    };
    assert.equal(list, [1, 3, 4]);
}

function first_done(list: int[]) -> int {
    scope {
        own job = spawn {
            nap(1);
            list[0]
        };
        spawn {
            defer { note(51001); }
            nap(1);
        };
        return await job;
    }
}

test "a return out of a scope waits for its tasks" {
    assert.equal(first_done([6]), 6);
    assert.equal(ended(51000), [1]);
}

test "a break out of a scope in a loop" {
    own list: int[] = [];
    for (own i in [1, 2, 3]) {
        scope {
            spawn |mut list| {
                nap(1);
                list.push(i);
            };
            if (i == 2) {
                break;
            }
        }
        list.push(0);
    }
    assert.equal(list, [1, 0, 2]);
}

test "what a task made, and what it was given" {
    own a = Crate { id: 51101 };
    scope {
        own job = spawn |own a| {
            own b = Crate { id: a.id + 1 };
            b
        };
        own b = await job;
        assert.equal(b.id, 51102);
        assert.equal(ended(51100), [1]);
    }
    assert.equal(ended(51100), [1, 2]);
}

test "a task calls a closure that looks" {
    own list = [1, 2];
    borrow sum = () -> { list[0] + list[1] };
    own total = 0;
    scope {
        own a = spawn { sum() };
        own b = spawn { sum() * 2 };
        total = await a + await b;
    }
    assert.equal(total, 9);
}

test "the same list for one scope after the other" {
    own list: int[] = [];
    for (own i in [1, 2, 3]) {
        scope {
            spawn |mut list| { list.push(i); };
        }
    }
    assert.equal(list, [1, 2, 3]);
}
