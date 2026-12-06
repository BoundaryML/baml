// `==` on a `@@rust_type` value compares its value where the kind has one
// (media, a regex, a csv record), and its identity where it has none (a
// hasher's state, a host's value).

function first_record(text: string) -> baml.csv.Record? {
    let r = baml.csv.reader(text);
    let next = r.next() catch (_) {
        _ => {
            return null;
        },
    };
    match (next) {
        baml.iter.Done => null,
        let rec: baml.csv.Record => rec,
    }
}

test "media compare by value" {
    let a = baml.media.Image.from_url("https://example.com/cat.png", "image/png");
    let b = baml.media.Image.from_url("https://example.com/cat.png", "image/png");
    assert.is_true(a == b);
    assert.is_true(baml.deep_copy(a) == a);
    assert.is_true(a != baml.media.Image.from_url("https://example.com/dog.png", "image/png"));
    assert.is_true(a != baml.media.Image.from_url("https://example.com/cat.png", "image/jpeg"));
    assert.is_true(
        baml.media.Image.from_base64("YWJj", "image/png") == baml.media.Image.from_base64("YWJj", "image/png")
    );
    assert.is_true(
        baml.media.Image.from_base64("YWJj", "image/png") != baml.media.Image.from_base64("YWJk", "image/png")
    );
    // Text that is not base64 has no content to compare: it compares as text.
    assert.is_true(baml.media.Image.from_base64("!", null) != baml.media.Image.from_base64("?", null));
    assert.is_true(baml.media.Image.from_base64("!", null) == baml.media.Image.from_base64("!", null));
    let seen: map<baml.media.Image, int> = map {};
    seen[baml.media.Image.from_base64("!", null)] = 1;
    assert.equal(seen[baml.media.Image.from_base64("!", null)], 1);
    assert.is_true(!seen.has(baml.media.Image.from_base64("?", null)));
}

test "media content is not shared with its caller" {
    // `bytes()` hands out a copy of what the value keeps.
    let img = baml.media.Image.from_base64("QQ==", null);
    let got = img.bytes();
    got[0] = 66;
    assert.equal(img.bytes()[0], 65);
    assert.equal(img.base64(), "QQ==");
    assert.is_true(img == baml.media.Image.from_base64("QQ==", null));
    // `from_bytes` keeps a copy of what it is given.
    let raw = uint8array.from_base64("QQ==");
    let built = baml.media.Image.from_bytes(raw, null);
    raw[0] = 67;
    assert.equal(built.bytes()[0], 65);
    assert.equal(built.base64(), "QQ==");
}

test "a regex compares by pattern and dialect" {
    let a = baml.regex.new("a+");
    assert.is_true(a == baml.regex.new("a+"));
    assert.is_true(baml.deep_copy(a) == a);
    assert.is_true(a != baml.regex.new("b+"));
    assert.is_true(a != baml.regex.new("a+", backtracking = true));
}

test "a csv record compares by value" {
    let a = first_record("x,y\n1,2\n");
    let b = first_record("x,y\n1,2\n");
    assert.is_true(a != null && a == b);
    assert.is_true(a != first_record("x,y\n1,3\n"));
    // The position a record was read at is part of it.
    assert.is_true(a != first_record("x,y\n\n1,2\n"));
}

test "a kind with no value apart from its state compares by identity" {
    let h = baml.hash.DefaultHasher.new();
    assert.is_true(h == h);
    assert.is_true(h != baml.hash.DefaultHasher.new());
    assert.is_true(baml.deep_copy(h) != h);
}
