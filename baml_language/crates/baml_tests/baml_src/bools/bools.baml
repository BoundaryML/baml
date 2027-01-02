class FixedBoolRng {
    draw: uint8array,

    implements baml.random.Rng {
        function random(self, bytes: int) -> uint8array {
            self.draw.clone()
        }
    }
}

test "bool_random" {
    assert.equal(bool.random(rng = FixedBoolRng { draw: b"\x00" }), false);
    assert.equal(bool.random(rng = FixedBoolRng { draw: b"\x80" }), true);
    own default = bool.random();
    assert.is_true(default || !default)
}
