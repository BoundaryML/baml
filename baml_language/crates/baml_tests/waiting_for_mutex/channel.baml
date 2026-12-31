class SyncCounter {
    n: int,
}

function channel_cancel_and_conservation_stress() -> int {
    own ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(3);
    own total = 80;
    own producer = spawn {
        own i = 1;
        while (i <= total) {
            ch.send(i);
            i += 1;
        }
        ch.close();
    };

    own sum = SyncCounter { n: 0 };
    own w = 0;
    while (w < 20) {
        own f = spawn {
            own v = ch.recv() catch (_) {
                baml.sync.ChannelClosed => 0,
            };
            baml.sync.atomic(sum, () -> void {
                sum.n += v;
            });
        };
        if (w % 2 == 0) {
            own _ = f.cancel();
        }
        own _ = (await f) catch (_) {
            baml.panics.Cancelled => null,
        };
        w += 1;
    }

    for (own x in ch) {
        baml.sync.atomic(sum, () -> void {
            sum.n += x;
        });
    }
    await producer;
    sum.n
}

test "cancelling channel receivers never drops in-flight items" {
    assert.equal(channel_cancel_and_conservation_stress(), 3240)
}
