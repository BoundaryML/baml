interface Equals {
    function eq(self, other: Self) -> bool throws never;

    function hash(self, state: root.hash.Hasher) -> void throws never;

    function neq(self, other: Self) -> bool throws never {
        !self.eq(other)
    }
}

interface Compare requires Equals {
    function cmp(self, other: Self) -> Ordering throws never;

    function lt(self, other: Self) -> bool throws never {
        self.cmp(other) == Ordering.Less
    }
    function le(self, other: Self) -> bool throws never {
        self.cmp(other) != Ordering.Greater
    }
    function gt(self, other: Self) -> bool throws never {
        self.cmp(other) == Ordering.Greater
    }
    function ge(self, other: Self) -> bool throws never {
        self.cmp(other) != Ordering.Less
    }

    function max(self, other: Self) -> Self throws never {
        match (self.cmp(other)) {
            Ordering.Less => other,
            Ordering.Equal => self,
            Ordering.Greater => self,
        }
    }

    function min(self, other: Self) -> Self throws never {
        match (self.cmp(other)) {
            Ordering.Less => self,
            Ordering.Equal => self,
            Ordering.Greater => other,
        }
    }

    function clamp(self, min: Self, max: Self) -> Self throws never {
        self.min(max).max(min)
    }
}

enum Ordering {
    Less,
    Equal,
    Greater,
}

//baml:dispatches eq neq
//baml:trust_me_bro
function equals_equals(a: unknown, b: unknown) -> bool throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call equals_equals(copy _1, copy _2) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

implement Equals for int {
    function eq(self, other: Self) -> bool throws never {
        self == other
    }
    function hash(self, state: root.hash.Hasher) -> void throws never {
        root._hash_structural_default(self, state)
    }
}

implement Compare for int {
    function cmp(self, other: Self) -> Ordering throws never {
        if (self < other) {
            Ordering.Less
        } else if (self > other) {
            Ordering.Greater
        } else {
            Ordering.Equal
        }
    }
}

implement Equals for bigint {
    function eq(self, other: Self) -> bool throws never {
        self == other
    }
    function hash(self, state: root.hash.Hasher) -> void throws never {
        root._hash_structural_default(self, state)
    }
}

implement Compare for bigint {
    function cmp(self, other: Self) -> Ordering throws never {
        if (self < other) {
            Ordering.Less
        } else if (self > other) {
            Ordering.Greater
        } else {
            Ordering.Equal
        }
    }
}

implement Equals for float {
    function eq(self, other: Self) -> bool throws never {
        self == other
    }
    function hash(self, state: root.hash.Hasher) -> void throws never {
        root._hash_structural_default(self, state)
    }
}

implement Compare for float {
    function cmp(self, other: Self) -> Ordering throws never {
        if (self < other) {
            Ordering.Less
        } else if (self > other) {
            Ordering.Greater
        } else {
            Ordering.Equal
        }
    }
}

implement Equals for bool {
    function eq(self, other: Self) -> bool throws never {
        self == other
    }
    function hash(self, state: root.hash.Hasher) -> void throws never {
        root._hash_structural_default(self, state)
    }
}

implement Compare for bool {
    function cmp(self, other: Self) -> Ordering throws never {
        match (self, other) {
            (let _self: false, let _other: false) => Ordering.Equal,
            (let _self: false, let _other: true) => Ordering.Less,
            (let _self: true, let _other: false) => Ordering.Greater,
            (let _self: true, let _other: true) => Ordering.Equal,
        }
    }
}

implement Equals for null {
    function eq(self, other: Self) -> bool throws never {
        true
    }
    function hash(self, state: root.hash.Hasher) -> void throws never {
        root._hash_structural_default(self, state)
    }
    function neq(self, other: Self) -> bool throws never {
        false
    }
}

implement Equals for string {
    function eq(self, other: Self) -> bool throws never {
        self == other
    }
    function hash(self, state: root.hash.Hasher) -> void throws never {
        root._hash_structural_default(self, state)
    }
}

implement Compare for string {
    function cmp(self, other: Self) -> Ordering throws never {
        if (self < other) {
            Ordering.Less
        } else if (self > other) {
            Ordering.Greater
        } else {
            Ordering.Equal
        }
    }
}

implement Equals for uint8array {
    function eq(self, other: Self) -> bool throws never {
        self._eq(other)
    }
    function hash(self, state: root.hash.Hasher) -> void throws never {
        root._hash_structural_default(self, state)
    }
}

implement<T> Equals for T[] {
    function eq(self, other: Self) -> bool throws never {
        root.ops.equals_equals(self, other)
    }
    function hash(self, state: root.hash.Hasher) -> void throws never {
        root._hash_structural_default(self, state)
    }
}

implement<K, V> Equals for map<K, V> {
    function eq(self, other: Self) -> bool throws never {
        root.ops.equals_equals(self, other)
    }
    function hash(self, state: root.hash.Hasher) -> void throws never {
        root._hash_structural_default(self, state)
    }
}
