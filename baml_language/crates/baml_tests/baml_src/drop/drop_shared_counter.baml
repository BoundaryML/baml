// Finalizers of several unreachable instances all run when the collector
// reclaims them, each adding its own id to a counter the instances share.

class CscCounter {
    value: int,
}

class CscTracked {
    id: int,
    counter: CscCounter,

    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.counter.value += self.id;
        }
    }
}

function csc_drop_tracked(counter: CscCounter) -> void throws never {
    own a = CscTracked { id: 10, counter: counter };
    own b = CscTracked { id: 32, counter: counter };
    own _ = a.id + b.id;
}

function csc_total() -> int throws never {
    own counter = CscCounter { value: 0 };
    csc_drop_tracked(counter);
    baml.sys.collect_garbage();
    own i = 0;
    while (i < 50) {
        own _ = `pad_${i}`;
        i += 1;
    }
    baml.sys.collect_garbage();
    counter.value
}

test "every_unreachable_instance_is_finalized_once" {
    assert.equal(csc_total(), 42)
}
