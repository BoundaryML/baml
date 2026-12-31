class Foo {
    a: int,
}

function f(foo: Foo) -> int {
    own /*keep*/ Foo { a } = foo;
    a
}
