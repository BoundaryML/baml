// A class implementing one generic interface twice, with different
// arguments, binds a different associated type in each impl. Projecting
// `T.Out` under a bound selects the impl by the bound's interface arguments.

interface Convert<Target> {
    type Out
    function convert(self, x: Target) -> Self.Out throws never
}

class Token {
    implements Convert<int> {
        type Out = string
        function convert(self, x: int) -> string throws never { x.to_string() }
    }
    implements Convert<string> {
        type Out = int
        function convert(self, x: string) -> int throws never { x.length() }
    }
}

function out_for_int<T extends Convert<int>>() -> string throws never {
    reflect.Type.of<T.Out>().to_string()
}

function out_for_string<T extends Convert<string>>() -> string throws never {
    reflect.Type.of<T.Out>().to_string()
}

test "a projection uses the impl selected by the bound's arguments" {
    assert.equal(out_for_int<Token>(), "string")
    assert.equal(out_for_string<Token>(), "int")
}
