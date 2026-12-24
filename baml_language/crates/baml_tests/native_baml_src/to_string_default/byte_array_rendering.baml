// A byte array renders as a list of its numbers.

test "byte_array_renders_as_a_list_of_numbers" {
    let bytes = baml.Uint8Array.zeroes(3);
    bytes[0] = 1;
    bytes[1] = 2;
    bytes[2] = 255;
    assert.equal(baml._to_string_default(bytes), "[1, 2, 255]")
}
