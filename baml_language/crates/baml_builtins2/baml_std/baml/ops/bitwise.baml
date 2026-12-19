interface BitAnd<Rhs extends root.Concrete> requires root.Concrete {
    type Output extends root.Concrete;
    function bit_and(self, rhs: Rhs) -> Self.Output throws never;
}

interface BitOr<Rhs extends root.Concrete> requires root.Concrete {
    type Output extends root.Concrete;
    function bit_or(self, rhs: Rhs) -> Self.Output throws never;
}

interface BitXor<Rhs extends root.Concrete> requires root.Concrete {
    type Output extends root.Concrete;
    function bit_xor(self, rhs: Rhs) -> Self.Output throws never;
}

interface ShiftLeft<Rhs extends root.Concrete> requires root.Concrete {
    type Output extends root.Concrete;
    function shl(self, rhs: Rhs) -> Self.Output throws never;
}

interface ShiftRight<Rhs extends root.Concrete> requires root.Concrete {
    type Output extends root.Concrete;
    function shr(self, rhs: Rhs) -> Self.Output throws never;
}

implement BitAnd<int> for int {
    type Output = int;
    function bit_and(self, rhs: int) -> int throws never {
        self & rhs
    }
}

implement BitOr<int> for int {
    type Output = int;
    function bit_or(self, rhs: int) -> int throws never {
        self | rhs
    }
}

implement BitXor<int> for int {
    type Output = int;
    function bit_xor(self, rhs: int) -> int throws never {
        self ^ rhs
    }
}

implement ShiftLeft<int> for int {
    type Output = int;
    function shl(self, rhs: int) -> int throws never {
        self << rhs
    }
}

implement ShiftRight<int> for int {
    type Output = int;
    function shr(self, rhs: int) -> int throws never {
        self >> rhs
    }
}

implement BitAnd<bigint> for int {
    type Output = bigint;
    function bit_and(self, rhs: bigint) -> bigint throws never {
        self & rhs
    }
}

implement BitOr<bigint> for int {
    type Output = bigint;
    function bit_or(self, rhs: bigint) -> bigint throws never {
        self | rhs
    }
}

implement BitXor<bigint> for int {
    type Output = bigint;
    function bit_xor(self, rhs: bigint) -> bigint throws never {
        self ^ rhs
    }
}

implement ShiftLeft<bigint> for int {
    type Output = bigint;
    function shl(self, rhs: bigint) -> bigint throws never {
        self << rhs
    }
}

implement ShiftRight<bigint> for int {
    type Output = bigint;
    function shr(self, rhs: bigint) -> bigint throws never {
        self >> rhs
    }
}

implement BitAnd<int> for bigint {
    type Output = bigint;
    function bit_and(self, rhs: int) -> bigint throws never {
        self & rhs
    }
}

implement BitOr<int> for bigint {
    type Output = bigint;
    function bit_or(self, rhs: int) -> bigint throws never {
        self | rhs
    }
}

implement BitXor<int> for bigint {
    type Output = bigint;
    function bit_xor(self, rhs: int) -> bigint throws never {
        self ^ rhs
    }
}

implement ShiftLeft<int> for bigint {
    type Output = bigint;
    function shl(self, rhs: int) -> bigint throws never {
        self << rhs
    }
}

implement ShiftRight<int> for bigint {
    type Output = bigint;
    function shr(self, rhs: int) -> bigint throws never {
        self >> rhs
    }
}

implement BitAnd<bigint> for bigint {
    type Output = bigint;
    function bit_and(self, rhs: bigint) -> bigint throws never {
        self & rhs
    }
}

implement BitOr<bigint> for bigint {
    type Output = bigint;
    function bit_or(self, rhs: bigint) -> bigint throws never {
        self | rhs
    }
}

implement BitXor<bigint> for bigint {
    type Output = bigint;
    function bit_xor(self, rhs: bigint) -> bigint throws never {
        self ^ rhs
    }
}

implement ShiftLeft<bigint> for bigint {
    type Output = bigint;
    function shl(self, rhs: bigint) -> bigint throws never {
        self << rhs
    }
}

implement ShiftRight<bigint> for bigint {
    type Output = bigint;
    function shr(self, rhs: bigint) -> bigint throws never {
        self >> rhs
    }
}
