function f() -> int {
    own v = foo.bar(aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa).baz(bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb).qux().0 catch (e) {
        _ => 1,
    };
    v
}
