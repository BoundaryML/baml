// A union arm that is a projection provides its declared bound's interfaces.
//
// `type Item extends UpNamed` makes every `T.Item` an `UpNamed`, so the
// union shares the interface with `UpA` and the member resolves through it.
interface UpNamed {
    function name(self) -> string throws never
}

interface UpHolder {
    type Item extends UpNamed
    function item(self) -> Self.Item throws never
}

class UpA {
    implements UpNamed {
        function name(self) -> string throws never { "a" }
    }
}

function up_value<T extends UpHolder>(x: T.Item | UpA) -> string throws never {
    let s = x.name();
     // ^ string
    s
}

// A visible `default implements` applies to every arm, projections included.
function up_default<T extends UpHolder>(t: T, b: bool) -> string throws never {
    let x: T.Item | UpA = if (b) { t.item() } else { UpA {} };
    let s = x.to_string();
     // ^ string
    s
}
