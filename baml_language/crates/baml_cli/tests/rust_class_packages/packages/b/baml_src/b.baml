rust class Bar {
    rust function wrap(foo: a.Foo) -> Bar
    rust function foo_value(self) -> int
}

// Makes a `Foo` of the other package in Rust.
rust function make_foo(value: int) -> a.Foo

testset "Rust classes of two packages" {
    test "a Foo from BAML is read as the struct of a in Rust" {
        let bar = Bar.wrap(a.Foo.new(7));
        assert.equal(bar.foo_value(), 7)
    }
    test "a Foo made in b's Rust code" {
        assert.equal(make_foo(3).value(), 3)
    }
}
