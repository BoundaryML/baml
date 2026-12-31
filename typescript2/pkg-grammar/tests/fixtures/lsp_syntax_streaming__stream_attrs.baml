class Foo {
    @stream.not_null
    bar: int
    @stream.done
    baz: string | int
    @stream.with_state
    quux: bool
}

@stream.done
class Foo2 {
    something: int
    tomething_else: bool
}
