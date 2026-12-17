testset "Rust functions of the standard library as values" {
    test "a function" {
        assert.equal(["a b", "c"].map(baml.url.percent_encode), ["a%20b", "c"]);
        let parent = baml.path.parent;
        assert.equal(parent("a/b"), "a")
    }
    test "a method" {
        let upper = "abc".to_upper_case;
        assert.equal(upper(), "ABC")
    }
}
