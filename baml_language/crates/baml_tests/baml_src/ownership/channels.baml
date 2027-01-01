// ownership: checked
//
// Values that tasks give to each other.

class Parcel {
    id: int

    implements baml.Drop {
        function drop(last self) -> void throws never {
            note(self.id);
        }
    }
}

function parcel(id: int) -> Parcel {
    Parcel { id: id }
}

test "a task gives a value to another" {
    own inbox = baml.sync.Channel.unbounded<int[]>();
    own tx = inbox.sender();
    scope {
        spawn |own tx| { tx.send([1, 2]); };
        own reply = inbox.recv();
        reply.push(3);
        assert.equal(reply, [1, 2, 3]);
    }
}

test "who receives a value owns it" {
    own inbox = baml.sync.Channel.unbounded<Parcel>();
    inbox.send(parcel(53001));
    inbox.send(parcel(53002));
    {
        own p = inbox.recv();
        assert.equal(p.id, 53001);
        assert.equal(ended(53000), []);
    }
    assert.equal(ended(53000), [1]);
    own q = inbox.recv();
    assert.equal(ended(53000), [1]);
    drop q;
    assert.equal(ended(53000), [1, 2]);
}

test "what nobody received ends with the channel" {
    own tx = {
        own inbox = baml.sync.Channel.unbounded<Parcel>();
        own tx = inbox.sender();
        tx.send(parcel(53101));
        tx.send(parcel(53102));
        own p = inbox.recv();
        drop p;
        assert.equal(ended(53100), [1]);
        tx
    };
    assert.equal(ended(53100), [1, 2]);
    assert.is_true(tx.is_closed());
    tx.send(parcel(53103)) catch (e) {
        baml.sync.ChannelClosed => { note(53104); }
    };
    assert.equal(ended(53100), [1, 2, 3, 4]);
}

test "a value that finds no room" {
    own inbox = baml.sync.Channel.bounded<Parcel>(1);
    inbox.try_send(parcel(53201));
    inbox.try_send(parcel(53202)) catch (e) {
        baml.sync.ChannelFull => { note(53203); }
    };
    assert.equal(ended(53200), [2, 3]);
    drop inbox;
    assert.equal(ended(53200), [2, 3, 1]);
}

test "a cancelled send" {
    own inbox = baml.sync.Channel.bounded<Parcel>(1);
    inbox.send(parcel(53301));
    scope {
        own job = spawn { inbox.send(parcel(53302)); };
        baml.sys.sleep(baml.time.Duration.from_milliseconds(5));
        own _ = job.cancel();
    }
    assert.equal(ended(53300), [2]);
    own p = inbox.recv();
    assert.equal(p.id, 53301);
}

test "many tasks send, one receives" {
    own inbox = baml.sync.Channel.bounded<int>(2);
    own total = 0;
    scope {
        for (own i in [1, 2, 3, 4, 5]) {
            own tx = inbox.sender();
            spawn |own tx| {
                for (own j in [1, 2, 3, 4]) {
                    tx.send(i * j);
                }
            };
        }
        for (own _ in [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20]) {
            total += inbox.recv();
        }
    }
    assert.equal(total, 150);
}

test "cancelling receivers never loses a value" {
    own ch = baml.sync.Channel.bounded<int>(3);
    own sum = baml.Mutex.new(0);
    scope {
        own tx = ch.sender();
        spawn |own tx| {
            own i = 1;
            while (i <= 80) {
                tx.send(i);
                i += 1;
            }
        };
        own w = 0;
        while (w < 20) {
            own job = spawn {
                own v = ch.recv();
                borrow mut s = sum.lock();
                s += v;
            };
            if (w % 2 == 0) {
                own _ = job.cancel();
            }
            await job catch (_) { baml.panics.Cancelled => null };
            w += 1;
        }
        borrow mut s = sum.lock();
        while (s < 3240) {
            s += ch.recv();
        }
    }
    borrow s = sum.lock();
    assert.equal(s, 3240);
}
