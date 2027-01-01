// ownership: checked
//
// A value that several tasks change, one at a time.

class Row {
    mut items: int[]
    mut name: string
}

class Coin {
    id: int

    implements baml.Drop {
        function drop(last self) -> void throws never {
            note(self.id);
        }
    }
}

class Torn {
    at: int
}

class Tracked {
    id: int
    log: baml.Mutex<int[]>

    implements baml.Drop {
        function drop(last self) -> void throws never {
            borrow mut log = self.log.lock();
            log.push(self.id);
        }
    }
}

function rest(ms: int) -> void {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
}

test "two tasks count" {
    own sold = baml.Mutex.new(0);
    scope {
        spawn {
            borrow mut count = sold.lock();
            count += 1;
        };
        spawn {
            borrow mut count = sold.lock();
            count += 1;
        };
    }
    borrow count = sold.lock();
    assert.equal(count, 2);
}

test "a task keeps the lock while it waits" {
    own total = baml.Mutex.new(0);
    scope {
        for (own i in [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]) {
            spawn {
                borrow mut t = total.lock();
                own before = t;
                rest(1);
                t = before + i;
            };
        }
    }
    borrow t = total.lock();
    assert.equal(t, 55);
}

test "a lock that isn't named" {
    own list = baml.Mutex.new([1]);
    list.lock().push(2);
    list.lock().push(3);
    assert.equal(list.lock().length(), 3);
}

function open_items(shared: baml.Mutex<Row>) -> int[] lends mut { shared } {
    borrow mut inside = shared.lock();
    lend inside.items
}

test "a piece of what is inside" {
    own shared = baml.Mutex.new(Row { items: [1], name: "a" });
    {
        borrow mut items = open_items(shared);
        items.push(2);
    }
    {
        borrow mut items = open_items(shared);
        items = [7];
    }
    borrow mut inside = shared.lock();
    assert.equal(inside.items, [7]);
    borrow mut first = inside.items[0];
    first += 1;
    drop first;
    assert.equal(inside.items, [8]);
}

test "an error opens the lock" {
    own shared = baml.Mutex.new([1]);
    {
        scope {
            spawn {
                borrow mut list = shared.lock();
                list.push(2);
                throw Torn { at: 1 };
            };
        }
    } catch (e) {
        Torn => {}
    };
    borrow list = shared.lock();
    assert.equal(list, [1, 2]);
}

test "a cancel opens the lock, and a cancelled wait leaves it" {
    own shared = baml.Mutex.new([1]);
    {
        scope {
            spawn {
                borrow mut list = shared.lock();
                list.push(2);
                rest(2000);
                list.push(9);
            };
            rest(3);
            spawn {
                borrow mut list = shared.lock();
                list.push(8);
            };
            rest(3);
            throw Torn { at: 1 };
        }
    } catch (e) {
        Torn => {}
    };
    borrow list = shared.lock();
    assert.equal(list, [1, 2]);
}

test "a new value for what is inside" {
    own shared = baml.Mutex.new(Coin { id: 52001 });
    {
        borrow mut c = shared.lock();
        c = Coin { id: 52002 };
        assert.equal(ended(52000), [1]);
    }
    own other = shared.clone();
    drop shared;
    assert.equal(ended(52000), [1]);
    drop other;
    assert.equal(ended(52000), [1, 2]);
}

test "a drop that reports to something shared" {
    own log = baml.Mutex.new([0]);
    {
        own tracked = Tracked { id: 1, log: log.clone() };
        own another = Tracked { id: 2, log: log.clone() };
    }
    borrow all = log.lock();
    assert.equal(all, [0, 2, 1]);
}

test "a lock that is lent to a task" {
    own shared = baml.Mutex.new(0);
    {
        borrow mut n = shared.lock();
        scope {
            spawn |mut n| {
                rest(1);
                n += 4;
            };
        }
        n += 1;
    }
    borrow n = shared.lock();
    assert.equal(n, 5);
}

test "a lock twice" {
    own shared = baml.Mutex.new(1);
    own got = {
        borrow a = shared.lock();
        borrow b = shared.lock();
        a + b
    } catch (e) {
        baml.panics.UserPanic => -1
    };
    assert.equal(got, -1);
    borrow c = shared.lock();
    assert.equal(c, 1);
}

test "a handle for each of many tasks" {
    own total = baml.Mutex.new(0);
    scope {
        for (own i in [1, 2, 3, 4, 5, 6, 7, 8]) {
            own mine = total.clone();
            spawn |own mine| {
                for (own j in [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]) {
                    borrow mut t = mine.lock();
                    t += 1;
                }
            };
        }
    }
    borrow t = total.lock();
    assert.equal(t, 80);
}

test "two values have a lock each" {
    own a = baml.Mutex.new<string[]>([]);
    own b = baml.Mutex.new<string[]>([]);
    scope {
        own ready = baml.sync.Channel.bounded<int>(1);
        own tx = ready.sender();
        own holder = spawn |own tx| {
            borrow mut inside = a.lock();
            inside.push("holder");
            tx.send(1);
            rest(10000);
        };
        ready.recv();
        b.lock().push("b");
        own _ = holder.cancel();
    }
    assert.equal(a.lock().length(), 1);
    assert.equal(b.lock().length(), 1);
}

test "a lock stays closed when a collection moves what is inside" {
    own shared = baml.Mutex.new(Row { items: [1], name: "a" });
    scope {
        own ready = baml.sync.Channel.bounded<int>(1);
        own tx = ready.sender();
        spawn |own tx| {
            borrow mut row = shared.lock();
            tx.send(1);
            baml.sys.collect_garbage();
            rest(5);
            baml.sys.collect_garbage();
            row.items.push(2);
        };
        ready.recv();
        borrow mut row = shared.lock();
        row.items.push(3);
    }
    borrow row = shared.lock();
    assert.equal(row.items, [1, 2, 3]);
}

class Account {
    mut balance: int
}

function transfer(from: baml.Mutex<Account>, to: baml.Mutex<Account>, amount: int) -> void {
    {
        borrow mut a = from.lock();
        rest(1);
        a.balance -= amount;
    }
    borrow mut b = to.lock();
    b.balance += amount;
}

test "transfers both ways at once" {
    own a = baml.Mutex.new(Account { balance: 1000 });
    own b = baml.Mutex.new(Account { balance: 1000 });
    scope {
        for (own _ in [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]) {
            spawn { transfer(a, b, 1) };
            spawn { transfer(b, a, 2) };
        }
    }
    borrow x = a.lock();
    borrow y = b.lock();
    assert.equal([x.balance, y.balance], [1010, 990]);
}

class Crowd {
    mut now: int
    mut most: int
}

test "a semaphore lets in no more than it has room for" {
    own room = baml.sync.Semaphore.new(2);
    own crowd = baml.Mutex.new(Crowd { now: 0, most: 0 });
    scope {
        for (own _ in [1, 2, 3, 4, 5, 6, 7, 8]) {
            spawn {
                room.with(() -> void {
                    {
                        borrow mut c = crowd.lock();
                        c.now += 1;
                        if (c.now > c.most) {
                            c.most = c.now;
                        }
                    }
                    rest(5);
                    crowd.lock().now -= 1;
                });
            };
        }
    }
    borrow c = crowd.lock();
    assert.equal([c.now, c.most], [0, 2]);
}
