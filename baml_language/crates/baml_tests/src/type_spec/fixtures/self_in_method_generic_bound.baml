// `Self` in the bound of a method's own generic parameter is the method's
// receiver type, and `Self.Item` in an `implements` method the block's member.
interface SimgSame<T> {
    function same(self, other: T) -> bool throws never
}

interface SimgHolder {
    type Item

    function any<U extends SimgSame<Self.Item>>(self, u: U) -> bool throws never
}

class SimgBox {
    v: int

    function matches<T extends SimgSame<Self>>(self, t: T) -> bool throws never {
        t.same(self)
     // ^^^^^^^^^^^^ bool
    }

    implements SimgHolder {
        type Item = int

        function any<U extends SimgSame<Self.Item>>(self, u: U) -> bool throws never {
            u.same(self.v)
         // ^^^^^^^^^^^^^^ bool
        }
    }
}

class SimgProbe {
    implements SimgSame<SimgBox> {
        function same(self, other: SimgBox) -> bool throws never { other.v == 1 }
    }

    implements SimgSame<int> {
        function same(self, other: int) -> bool throws never { other == 1 }
    }
}

function simg_main() -> bool throws never {
    let b = SimgBox { v: 1 };
    let whole = b.matches(SimgProbe {});
     // ^^^^^ bool
    let part = b.any(SimgProbe {});
     // ^^^^ bool
    whole && part
}
