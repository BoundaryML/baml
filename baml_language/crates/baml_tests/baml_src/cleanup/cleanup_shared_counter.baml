// Finalizers of several unreachable instances all run when the collector
// reclaims them, each adding its own id to a counter the instances share.

class CscCounter {
    value: baml.sync.Mutex<int>,
}

class CscTracked {
    id: int,
    counter: CscCounter,

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            self.counter.value.with((mut v) -> {
                v += self.id;
            });
        }
    }
}

function csc_drop_tracked(counter: CscCounter) -> void throws never {
    let a = CscTracked { id: 10, counter: counter.clone() };
    let b = CscTracked { id: 32, counter: counter.clone() };
    let _ = a.id + b.id;
}

function csc_total() -> int throws never {
    let counter = CscCounter { value: baml.sync.Mutex.new(0) };
    csc_drop_tracked(counter);
    baml.sys.collect_garbage();
    let i = 0;
    while (i < 50) {
        let _ = `pad_${i}`;
        i += 1;
    }
    baml.sys.collect_garbage();
    counter.value.with((mut v) -> { v })
}

test "every_unreachable_instance_is_finalized_once" {
    assert.equal(csc_total(), 42)
}
