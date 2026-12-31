class SyncCounter {
    n: int,
}

function channel_cancel_and_conservation_stress() -> int {
    let ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(3);
    let total = 80;
    let producer = spawn {
        let i = 1;
        while (i <= total) {
            ch.send(i);
            i += 1;
        }
        ch.close();
    };

    let sum = SyncCounter { n: 0 };
    let w = 0;
    while (w < 20) {
        let f = spawn {
            let v = ch.recv() catch (_) {
                baml.sync.ChannelClosed => 0,
            };
            baml.sync.atomic(sum, () -> void {
                sum.n += v;
            });
        };
        if (w % 2 == 0) {
            let _ = f.cancel();
        }
        let _ = (await f) catch (_) {
            baml.panics.Cancelled => null,
        };
        w += 1;
    }

    for (let x in ch) {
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
