// A seeded generator owns its state: a deep copy copies the state, so the copy
// draws the same stream as the original from then on, independently of it.

function random_seed() -> uint8array {
    "0123456789abcdef0123456789abcdef".to_utf8()
}

function xoshiro_copy_draws_independently() -> bool {
    let original = baml.random.Xoshiro256PlusPlus.new(seed = random_seed());
    let copy = baml.deep_copy(original);
    let first = original.random_int();
    let second = original.random_int();
    // The copy starts where the original was when copied, and drawing from
    // the original did not advance it.
    copy.random_int() == first && copy.random_int() == second && first != second
}

test "xoshiro_deep_copy_draws_independently" {
    assert.is_true(xoshiro_copy_draws_independently())
}

function chacha_copy_draws_independently() -> bool {
    let original = baml.random.ChaCha20.new(seed = random_seed());
    let copy = baml.deep_copy(original);
    let first = original.random_int();
    let second = original.random_int();
    copy.random_int() == first && copy.random_int() == second && first != second
}

test "chacha_deep_copy_draws_independently" {
    assert.is_true(chacha_copy_draws_independently())
}

// Two generators seeded the same agree draw for draw, and each draw advances
// a generator's state.
function xoshiro_draws(seed: uint8array) -> int[] {
    let rng = baml.random.Xoshiro256PlusPlus.new(seed = seed);
    [rng.random_int(), rng.random_int()]
}

test "xoshiro_same_seed_same_stream" {
    assert.equal(xoshiro_draws(random_seed()), xoshiro_draws(random_seed()))
}

function xoshiro_draws_differ() -> bool {
    let draws = xoshiro_draws(random_seed());
    draws[0] != draws[1]
}

test "xoshiro_draws_advance_the_state" {
    assert.is_true(xoshiro_draws_differ())
}

function chacha_draws(seed: uint8array) -> int[] {
    let rng = baml.random.ChaCha20.new(seed = seed);
    [rng.random_int(), rng.random_int()]
}

test "chacha_same_seed_same_stream" {
    assert.equal(chacha_draws(random_seed()), chacha_draws(random_seed()))
}

test "random_returns_the_requested_byte_count" {
    assert.equal(baml.random.Xoshiro256PlusPlus.new(seed = random_seed()).random(16).length(), 16)
}

// `SystemRandom.random` is a native IO function: the call has to reach the
// host's system calls and come back with the bytes.
test "system_random_returns_the_requested_byte_count" {
    assert.equal(baml.random.SystemRandom.get().random(24).length(), 24)
}

// With no seed, `ChaCha20.new` seeds itself from `SystemRandom`.
test "chacha_without_a_seed_uses_system_entropy" {
    assert.equal(baml.random.ChaCha20.new().random(8).length(), 8)
}

// A generator behind an `Rng`-typed parameter dispatches to its own
// implementation, for a pure BAML implementor and a native IO one alike.
function draw_int(rng: baml.random.Rng) -> int {
    rng.random_int()
}

function draw_bytes(rng: baml.random.Rng, count: int) -> int {
    rng.random(count).length()
}

test "rng_dispatches_to_a_seeded_implementor" {
    assert.equal(
        draw_int(baml.random.Xoshiro256PlusPlus.new(seed = random_seed()).upcast<baml.random.Rng>()),
        baml.random.Xoshiro256PlusPlus.new(seed = random_seed()).random_int(),
    )
}

test "rng_dispatches_to_system_random" {
    assert.equal(draw_bytes(baml.random.SystemRandom.get().upcast<baml.random.Rng>(), 24), 24)
}

// A native IO method torn off its receiver is still callable as a value.
function system_random_method_value(count: int) -> int {
    let f = baml.random.SystemRandom.get().random;
    f(count).length()
}

test "system_random_method_value_invokes" {
    assert.equal(system_random_method_value(16), 16)
}
