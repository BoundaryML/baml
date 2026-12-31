// `EvColor.Red | EvColor.Green` is every variant, so it is the type `EvColor`:
// an impl written with one spelling is found through the other.

enum EvColor {
    Red,
    Green,
}

enum EvOnly {
    One,
}

interface EvConv<T> {
    function conv(self) -> string throws never;
}

class EvAllVariants {
    implements EvConv<EvColor.Red | EvColor.Green> {
        function conv(self) -> string throws never {
            "all"
        }
    }
}

class EvOnlyVariant {
    implements EvConv<EvOnly.One> {
        function conv(self) -> string throws never {
            "only"
        }
    }
}

class EvOneVariant {
    implements EvConv<EvColor.Red> {
        function conv(self) -> string throws never {
            "red"
        }
    }
}

function ev_call(c: EvConv<EvColor>) -> string {
    c.conv()
}

function ev_call_only(c: EvConv<EvOnly>) -> string {
    c.conv()
}

test "an_impl_over_every_variant_is_an_impl_over_the_enum" {
    let all: unknown = EvAllVariants {};
    assert.is_true(all is EvConv<EvColor>);
    assert.is_true(all is EvConv<EvColor.Red | EvColor.Green>);
    assert.is_true(
        reflect.Type.of<EvAllVariants>().implements(reflect.Type.of<EvConv<EvColor>>()),
    )
}

test "a_call_through_the_enum_reaches_an_impl_over_every_variant" {
    assert.equal(ev_call(EvAllVariants {}), "all")
}

test "a_call_through_a_one_variant_enum_reaches_an_impl_over_the_variant" {
    assert.equal(ev_call_only(EvOnlyVariant {}), "only")
}

test "an_impl_over_some_variants_is_not_an_impl_over_the_enum" {
    let one: unknown = EvOneVariant {};
    assert.is_true(one is EvConv<EvColor.Red>);
    assert.is_true(!(one is EvConv<EvColor>))
}
