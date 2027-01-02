// Finalizers of several unreachable instances all run when the collector
// reclaims them, each adding its own id to a counter the instances share.

class CscCounter {
    mut value: int,
}

class CscTracked {
    id: int,
    counter: baml.sync.Mutex<CscCounter>,

    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.counter.with((g) -> {
            g.value += self.id;
            })
        }
    }
}

function csc_drop_tracked(counter: baml.sync.Mutex<CscCounter>) -> void throws never {
    own a = CscTracked { id: 10, counter: counter.clone() };
    own b = CscTracked { id: 32, counter: counter.clone() };
    own _ = a.id + b.id;
}

function csc_total() -> int throws never {
    own counter = baml.sync.Mutex.new(CscCounter { value: 0 });
    csc_drop_tracked(counter);
    baml.sys.collect_garbage();
    own i = 0;
    while (i < 50) {
        own _ = `pad_${i}`;
        i += 1;
    }
    baml.sys.collect_garbage();
    counter.with((g) -> {
    g.value
    })
}

test "every_unreachable_instance_is_finalized_once" {
    assert.equal(csc_total(), 42)
}
