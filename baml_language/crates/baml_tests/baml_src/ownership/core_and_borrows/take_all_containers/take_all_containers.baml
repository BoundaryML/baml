function run_case() -> string throws never {
    // 1. `T[].take_all()`
    own xs = [1, 2, 3];
    own xs_taken = xs.take_all();
    own xs_len_after = xs.length();
    own xs_second = xs.take_all().length();
    xs.push(99);
    xs_taken.push(4);
    own s1 = xs_len_after.to_string()
        + ":"
        + xs_second.to_string()
        + ":"
        + xs.length().to_string()
        + ":"
        + xs_taken.length().to_string()
        + ":"
        + xs_taken[0].to_string()
        + ","
        + xs_taken[3].to_string();

    // 2. `map<K, V>.take_all()`
    own m: map<string, int> = { "a": 10, "b": 20 };
    own m_taken = m.take_all();
    own m_len_after = m.length();
    own m_second = m.take_all().length();
    m["c"] = 30;
    m_taken["d"] = 40;
    own s2 = m_len_after.to_string()
        + ":"
        + m_second.to_string()
        + ":"
        + m.length().to_string()
        + ":"
        + m_taken.length().to_string()
        + ":"
        + m_taken["a"].to_string()
        + ","
        + m_taken["b"].to_string();

    // 3. `uint8array.take_all()`
    own bs = b"hello";
    own bs_taken = bs.take_all();
    own bs_len_after = bs.length();
    own bs_second = bs.take_all().length();
    bs_taken[0] = 72; // 'H'
    own s3 = bs_len_after.to_string()
        + ":"
        + bs_second.to_string()
        + ":"
        + bs.length().to_string()
        + ":"
        + bs_taken.length().to_string()
        + ":"
        + bs_taken.to_string();

    s1 + "|" + s2 + "|" + s3
}

test "take_all on array map and uint8array" {
    assert.equal(run_case(), "0:0:1:4:1,4|0:0:1:3:10,20|0:0:0:5:Hello")
}
