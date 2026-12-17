enum Color {
    Red,
    Green,
}

type Level = "low" | "high" | 3 | true;

rust function add(a: int, b: int) -> int

rust function half(x: float) -> float

rust function not(x: bool) -> bool

rust function nothing() -> null

rust function shout(text: string) -> string

rust function same_text(text: string) -> string

rust function reversed(data: uint8array) -> uint8array

rust function square(big: bigint) -> bigint

rust function other(color: Color) -> Color

rust function higher(level: Level) -> Level?

rust function swap(pair: (int, string)) -> (string, int)

rust function double_all(numbers: int[]) -> int[]

rust function count_words(words: string[]) -> map<string, int>

rust function words(text: string) -> string[]

rust function split_bytes(data: uint8array) -> uint8array[]

rust function describe(value: int | string | null) -> string

rust function parse(text: string) -> int | float | string | null

rust function or_zero(value: int?) -> int

// Names that mean something in Rust.
rust function keywords(type: int, baml: int, self_: int, fn: int) -> int

testset "values" {
    test "numbers" {
        assert.equal(add(2, 3), 5);
        assert.equal(add(-2, 1), -1);
        assert.equal(half(3.0), 1.5);
        assert.equal(not(true), false);
        assert.equal(nothing(), null)
    }
    test "strings, short and long" {
        assert.equal(shout("hé"), "HÉ");
        assert.equal(shout(""), "");
        let long = "a long string that does not fit in place 🌍";
        assert.equal(same_text(long), long);
        assert.equal(same_text("short"), "short")
    }
    test "bytes and big numbers" {
        assert.equal(reversed("abc".to_utf8()), "cba".to_utf8());
        assert.equal(
            square(12345678901234567890n),
            152415787532388367501905199875019052100n,
        );
        assert.equal(square(-3n), 9n)
    }
    test "enums and literals" {
        assert.equal(other(Color.Red), Color.Green);
        assert.equal(higher("low"), "high");
        assert.equal(higher("high"), 3);
        assert.equal(higher(3), true);
        assert.equal(higher(true), null)
    }
    test "several values in one" {
        assert.equal(swap((1, "a")), ("a", 1));
        assert.equal(double_all([1, 2, 3]), [2, 4, 6]);
        assert.equal(double_all([]), []);
        assert.equal(count_words(["a", "b", "a"]), { "a": 2, "b": 1 })
    }
    test "lists and maps have the types that were declared" {
        let counts: unknown = count_words(["a"]);
        assert.is_true(counts is map<string, int>);
        let words: unknown = words("a b");
        assert.is_true(words is string[]);
        let parts: unknown = split_bytes("ab".to_utf8());
        assert.is_true(parts is uint8array[])
    }
    test "one of several types" {
        assert.equal(describe(7), "int 7");
        assert.equal(describe("x"), "string x");
        assert.equal(describe(null), "null");
        assert.equal(parse("7"), 7);
        assert.equal(parse("7.5"), 7.5);
        assert.equal(parse("x"), "x");
        assert.equal(parse(""), null);
        assert.equal(or_zero(null), 0);
        assert.equal(or_zero(4), 4)
    }
    test "names that are keywords in Rust" {
        assert.equal(keywords(1, 10, 100, 1000), 1111)
    }
}
