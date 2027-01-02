class RecordingHasherState {
    mut bytes: uint8array
    mut writes: int
}

class RecordingHasher {
    state: baml.sync.Mutex<RecordingHasherState>

    function bytes(self) -> uint8array throws never {
        self.state.with((g) -> {
        g.bytes.clone()
        })
    }

    function writes(self) -> int throws never {
        self.state.with((g) -> {
        g.writes
        })
    }

    implements baml.hash.Hasher {
        function write(self, bytes: uint8array) -> void throws never {
            self.state.with((g) -> {
            g.bytes = g.bytes.concat(bytes);
            g.writes += 1;
            })
        }

        function finish(self) -> int throws never {
            self.state.with((g) -> {
            g.bytes.length()
            })
        }
    }
}

class ManualHash {
    value: string

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.value == other.value
        }

        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.value.hash(state)
        }
    }
}

function new_recording_hasher() -> RecordingHasher throws never {
    RecordingHasher {
        state: baml.sync.Mutex.new(RecordingHasherState { bytes: b"", writes: 0 }),
    }
}

function feed<T extends baml.ops.Equals>(value: T, state: baml.hash.Hasher) -> void throws never {
    value.hash(state)
}

function write_through_interface(state: baml.hash.Hasher, bytes: uint8array) -> int throws never {
    state.write(bytes)
    state.finish()
}

test "default hasher streams bytes independently of chunking" {
    own whole = baml.hash.DefaultHasher.new();
    whole.write("abcdef".to_utf8())
    own chunks = baml.hash.DefaultHasher.new();
    chunks.write("ab".to_utf8())
    chunks.write("".to_utf8())
    chunks.write("cdef".to_utf8())
    assert.equal(chunks.finish(), whole.finish())
}

test "finish is repeatable and does not reset" {
    own state = baml.hash.DefaultHasher.new();
    state.write("abc".to_utf8())
    own first = state.finish();
    assert.equal(state.finish(), first)
    state.write("def".to_utf8())
    own expected = baml.hash.DefaultHasher.new();
    expected.write("abcdef".to_utf8())
    assert.equal(state.finish(), expected.finish())
}

test "hasher references share the same state" {
    own state = baml.hash.DefaultHasher.new();
    borrow alias: baml.hash.Hasher = state;
    alias.write("shared".to_utf8())
    own expected = baml.hash.DefaultHasher.new();
    expected.write("shared".to_utf8())
    assert.equal(state.finish(), expected.finish())
}

test "users can implement Hasher and use its methods as values" {
    own state = new_recording_hasher();
    assert.equal(write_through_interface(state, "abc".to_utf8()), 3)
    borrow view: baml.hash.Hasher = state;
    borrow write = view.write;
    borrow finish = view.finish;
    write("de".to_utf8())
    assert.equal(finish(), 5)
    assert.equal(state.bytes(), "abcde".to_utf8())
}

test "custom Hash feeds the caller's Hasher without extra encoding" {
    own state = new_recording_hasher();
    feed(ManualHash { value: "hello" }, state)
    own expected = new_recording_hasher();
    "hello".hash(expected)
    assert.equal(state.bytes(), expected.bytes())
    assert.is_true(state.writes() > 0)
    assert.equal(state.finish(), state.bytes().length())
}

interface HashableItem requires baml.ops.Equals {}

interface HashableChild requires HashableItem {}

class HashableNumber {
    value: int

    implements HashableItem {}
    implements HashableChild {}
}

class AbstractHashField {
    item: HashableChild
}

test "Hash requirements remain visible through abstract fields" {
    own first = baml.hash.DefaultHasher.new();
    own second = baml.hash.DefaultHasher.new();
    AbstractHashField { item: HashableNumber { value: 17 } }.hash(first)
    AbstractHashField { item: HashableNumber { value: 17 } }.hash(second)
    assert.equal(first.finish(), second.finish())
}

class ScratchCell {
    mut value: int[]
}

class AllocatingHasher {
    delegate: baml.hash.DefaultHasher
    scratch: baml.sync.Mutex<ScratchCell>

    function scratch_snapshot(self) -> int[] throws never {
        self.scratch.with((g) -> {
        g.value.clone()
        })
    }

    implements baml.hash.Hasher {
        function write(self, bytes: uint8array) -> void throws never {
            own index = 0;
            while (index < 4096) {
                self.scratch.with((g) -> {
                    g.value = [index, index + 1];
                });
                index += 1;
            }
            self.delegate.write(bytes)
        }

        function finish(self) -> int throws never {
            self.delegate.finish()
        }
    }
}

test "structural hashing retains pending values across allocation callbacks" {
    own values = [
        ManualHash { value: "first" },
        ManualHash { value: "second" },
        ManualHash { value: "third" },
    ];
    own expected = baml.hash.DefaultHasher.new();
    values.hash(expected)
    own allocating = AllocatingHasher {
        delegate: baml.hash.DefaultHasher.new(),
        scratch: baml.sync.Mutex.new(ScratchCell { value: [] }),
    };
    values.hash(allocating)
    assert.equal(allocating.finish(), expected.finish())
    assert.equal(allocating.scratch_snapshot(), [4095, 4096])
}

class FailingHasher {
    implements baml.hash.Hasher {
        function write(self, bytes: uint8array) -> void throws never {
            assert.is_true(false)
        }

        function finish(self) -> int throws never {
            0
        }
    }
}

test "hasher callback panics propagate and leave the caller usable" {
    own caught = {
        [1, 2].hash(FailingHasher {});
        false
    } catch (error) {
        own error: baml.panics.AssertionFailed => true
    };
    assert.is_true(caught)
    own state = baml.hash.DefaultHasher.new();
    1.hash(state)
    own expected = baml.hash.DefaultHasher.new();
    1.hash(expected)
    assert.equal(state.finish(), expected.finish())
}

class OptionalHash {
    value: int

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.value == other.value
        }

        function hash(self, state: baml.hash.Hasher, salt: int = 7) -> void throws never {
            (self.value + salt).hash(state)
        }
    }
}

class ObservedCell {
    mut value: int
}

class OptionalWriter {
    delegate: baml.hash.DefaultHasher
    observed: baml.sync.Mutex<ObservedCell>

    function observed_value(self) -> int throws never {
        self.observed.with((g) -> {
        g.value
        })
    }

    implements baml.hash.Hasher {
        function write(self, bytes: uint8array, marker: int = 17) -> void throws never {
            self.observed.with((g) -> {
            g.value = marker;
            self.delegate.write(bytes)
            })
        }

        function finish(self) -> int throws never {
            self.delegate.finish()
        }
    }
}

test "Hash and Hasher callbacks preserve optional implementation parameters" {
    own state = OptionalWriter {
        delegate: baml.hash.DefaultHasher.new(),
        observed: baml.sync.Mutex.new(ObservedCell { value: 0 }),
    };
    feed(OptionalHash { value: 1 }, state)
    own expected = baml.hash.DefaultHasher.new();
    8.hash(expected)
    assert.equal(state.finish(), expected.finish())
    assert.equal(state.observed_value(), 17)
}
