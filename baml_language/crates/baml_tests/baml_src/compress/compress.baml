// `baml.compress`. The bytes in `gunzip_reads_python_gzip` are from CPython 3.13:
// `gzip.compress(b"hello hello hello", mtime=0)`.

function compress_error(action: () -> unknown throws unknown) -> string {
    {
        action();
        "no error"
    } catch (e) {
        baml.errors.InvalidArgument { message } => message,
        _ => "not an InvalidArgument error"
    }
}

test "gzip_round_trips_text" {
    for (let text in ["", "the quick brown fox", "café ﬁ 中文"]) {
        let packed = baml.compress.gzip(text.to_utf8());
        assert.equal(baml.String.from_utf8(baml.compress.gunzip(packed)), text);
    }
}

test "gunzip_reads_python_gzip" {
    let packed = baml.Uint8Array.from_hex("1f8b08000000000002ffcb48cdc9c957c84090008088f9e511000000");
    assert.equal(baml.String.from_utf8(baml.compress.gunzip(packed)), "hello hello hello")
}

test "gzip_level_changes_size" {
    let input = "ab".repeat(2000).to_utf8();
    let stored = baml.compress.gzip(input, level = 0);
    let best = baml.compress.gzip(input, level = 9);
    assert.is_true(best.length() < 100);
    assert.is_true(stored.length() > input.length());
    assert.equal(baml.compress.gunzip(stored), input)
}

test "gzip_rejects_bad_level" {
    assert.contains(compress_error(() -> { baml.compress.gzip(b"x", level = 10) }), "level")
}

test "gunzip_rejects_bad_data_and_big_output" {
    assert.contains(compress_error(() -> { baml.compress.gunzip(b"not gzip") }), "gunzip");
    let bomb = baml.compress.gzip("a".repeat(1000000).to_utf8());
    assert.contains(compress_error(() -> { baml.compress.gunzip(bomb, max_size = 1000) }), "max_size")
}
