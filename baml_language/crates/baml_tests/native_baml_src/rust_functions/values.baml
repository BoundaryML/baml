testset "Rust functions of the standard library as values" {
    test "a function" {
        own encode = baml.url.percent_encode;
        assert.equal(["a b", "c"].map((s) -> { encode(s) }), ["a%20b", "c"]);
        own parent = baml.path.parent;
        assert.equal(parent("a/b"), "a")
    }
    test "a method" {
        own upper = "abc".to_upper_case;
        assert.equal(upper(), "ABC")
    }
}
