// Under ownership, `_ty` on every `reflect.*` kind view is a frozen field, so
// attempting to forge a kind view by overwriting `._ty` is rejected at compile
// time rather than panicking at runtime.

function assert_forging_rejected(snippet: string) -> void {
    own rejected = {
        own _ = reflect.Package.compile({ "main.baml": snippet });
        false
    } catch (e) {
        reflect.errors.CompilationError => e.diagnostics.some((d) -> bool {
            d.message.includes("goes through a frozen field")
        }),
        _ => false,
    };
    assert.is_true(rejected)
}

test "a forged class view panics" {
    assert_forging_rejected(`
        class C { x: int }
        function f() -> void {
            own c = C.type().as_class() ?? throw "c";
            c._ty = int.type();
        }
    `)
}

test "a forged enum view panics" {
    assert_forging_rejected(`
        enum E { A }
        function f() -> void {
            own en = E.type().as_enum() ?? throw "e";
            en._ty = int.type();
        }
    `)
}

test "a forged union view panics" {
    assert_forging_rejected(`
        function f() -> void {
            own u = reflect.Type.of<int | string>().as_union() ?? throw "u";
            u._ty = int.type();
        }
    `)
}

test "a forged literal view panics" {
    assert_forging_rejected(`
        function f() -> void {
            own l = reflect.Type.of<"hi">().as_literal() ?? throw "l";
            l._ty = int.type();
        }
    `)
}

test "a forged array view panics" {
    assert_forging_rejected(`
        function f() -> void {
            own a = reflect.Type.of<int[]>().as_array() ?? throw "a";
            a._ty = int.type();
        }
    `)
}

test "a forged map view panics" {
    assert_forging_rejected(`
        function f() -> void {
            own m = reflect.Type.of<map<string, int>>().as_map() ?? throw "m";
            m._ty = int.type();
        }
    `)
}

test "a forged interface view panics" {
    assert_forging_rejected(`
        interface I { function f(self) -> int throws never; }
        function f() -> void {
            own i = reflect.Type.of<I>().as_interface() ?? throw "i";
            i._ty = int.type();
        }
    `)
}

test "a forged primitive view panics" {
    assert_forging_rejected(`
        class C { x: int }
        function f() -> void {
            own p = int.type().as_primitive() ?? throw "p";
            p._ty = C.type();
        }
    `)
}

test "a forged function view panics" {
    assert_forging_rejected(`
        type FnT = (x: int) -> int throws never;
        function f() -> void {
            own f = reflect.Type.of<FnT>().as_function() ?? throw "f";
            f._ty = int.type();
        }
    `)
}

test "a forged tuple view panics" {
    assert_forging_rejected(`
        function f() -> void {
            own t = reflect.Type.of<(int, string)>().as_tuple() ?? throw "t";
            t._ty = int.type();
        }
    `)
}
