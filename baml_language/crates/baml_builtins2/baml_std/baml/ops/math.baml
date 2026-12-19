interface Add<Rhs extends root.Concrete> requires root.Concrete {
    type Output extends root.Concrete;
    function add(self, rhs: Rhs) -> Self.Output throws never;
}

interface Subtract<Rhs extends root.Concrete> requires root.Concrete {
    type Output extends root.Concrete;
    function sub(self, rhs: Rhs) -> Self.Output throws never;
}

interface Multiply<Rhs extends root.Concrete> requires root.Concrete {
    type Output extends root.Concrete;
    function mul(self, rhs: Rhs) -> Self.Output throws never;
}

interface Divide<Rhs extends root.Concrete> requires root.Concrete {
    type Output extends root.Concrete;
    function div(self, rhs: Rhs) -> Self.Output throws never;
}

interface Remainder<Rhs extends root.Concrete> requires root.Concrete {
    type Output extends root.Concrete;
    function rem(self, rhs: Rhs) -> Self.Output throws never;
}

interface Negate requires root.Concrete {
    type Output extends root.Concrete;
    function neg(self) -> Self.Output throws never;
}

implement Add<int> for int {
    type Output = int;
    function add(self, rhs: int) -> int throws never {
        self + rhs
    }
}

implement Subtract<int> for int {
    type Output = int;
    function sub(self, rhs: int) -> int throws never {
        self - rhs
    }
}

implement Multiply<int> for int {
    type Output = int;
    function mul(self, rhs: int) -> int throws never {
        self * rhs
    }
}

implement Divide<int> for int {
    type Output = int;
    function div(self, rhs: int) -> int throws never {
        self / rhs
    }
}

implement Remainder<int> for int {
    type Output = int;
    function rem(self, rhs: int) -> int throws never {
        self % rhs
    }
}

implement Negate for int {
    type Output = int;
    function neg(self) -> int throws never {
        -self
    }
}

implement Add<float> for float {
    type Output = float;
    function add(self, rhs: float) -> float throws never {
        self + rhs
    }
}

implement Subtract<float> for float {
    type Output = float;
    function sub(self, rhs: float) -> float throws never {
        self - rhs
    }
}

implement Multiply<float> for float {
    type Output = float;
    function mul(self, rhs: float) -> float throws never {
        self * rhs
    }
}

implement Divide<float> for float {
    type Output = float;
    function div(self, rhs: float) -> float throws never {
        self / rhs
    }
}

implement Remainder<float> for float {
    type Output = float;
    function rem(self, rhs: float) -> float throws never {
        self % rhs
    }
}

implement Negate for float {
    type Output = float;
    function neg(self) -> float throws never {
        -self
    }
}

implement Add<int> for float {
    type Output = float;
    function add(self, rhs: int) -> float throws never {
        self + rhs
    }
}

implement Subtract<int> for float {
    type Output = float;
    function sub(self, rhs: int) -> float throws never {
        self - rhs
    }
}

implement Multiply<int> for float {
    type Output = float;
    function mul(self, rhs: int) -> float throws never {
        self * rhs
    }
}

implement Divide<int> for float {
    type Output = float;
    function div(self, rhs: int) -> float throws never {
        self / rhs
    }
}

implement Remainder<int> for float {
    type Output = float;
    function rem(self, rhs: int) -> float throws never {
        self % rhs
    }
}

implement Add<float> for int {
    type Output = float;
    function add(self, rhs: float) -> float throws never {
        self + rhs
    }
}

implement Subtract<float> for int {
    type Output = float;
    function sub(self, rhs: float) -> float throws never {
        self - rhs
    }
}

implement Multiply<float> for int {
    type Output = float;
    function mul(self, rhs: float) -> float throws never {
        self * rhs
    }
}

implement Divide<float> for int {
    type Output = float;
    function div(self, rhs: float) -> float throws never {
        self / rhs
    }
}

implement Remainder<float> for int {
    type Output = float;
    function rem(self, rhs: float) -> float throws never {
        self % rhs
    }
}

implement Add<bigint> for bigint {
    type Output = bigint;
    function add(self, rhs: bigint) -> bigint throws never {
        self + rhs
    }
}

implement Subtract<bigint> for bigint {
    type Output = bigint;
    function sub(self, rhs: bigint) -> bigint throws never {
        self - rhs
    }
}

implement Multiply<bigint> for bigint {
    type Output = bigint;
    function mul(self, rhs: bigint) -> bigint throws never {
        self * rhs
    }
}

implement Divide<bigint> for bigint {
    type Output = bigint;
    function div(self, rhs: bigint) -> bigint throws never {
        self / rhs
    }
}

implement Remainder<bigint> for bigint {
    type Output = bigint;
    function rem(self, rhs: bigint) -> bigint throws never {
        self % rhs
    }
}

implement Negate for bigint {
    type Output = bigint;
    function neg(self) -> bigint throws never {
        -self
    }
}

implement Add<int> for bigint {
    type Output = bigint;
    function add(self, rhs: int) -> bigint throws never {
        self + rhs
    }
}

implement Subtract<int> for bigint {
    type Output = bigint;
    function sub(self, rhs: int) -> bigint throws never {
        self - rhs
    }
}

implement Multiply<int> for bigint {
    type Output = bigint;
    function mul(self, rhs: int) -> bigint throws never {
        self * rhs
    }
}

implement Divide<int> for bigint {
    type Output = bigint;
    function div(self, rhs: int) -> bigint throws never {
        self / rhs
    }
}

implement Remainder<int> for bigint {
    type Output = bigint;
    function rem(self, rhs: int) -> bigint throws never {
        self % rhs
    }
}

implement Add<bigint> for int {
    type Output = bigint;
    function add(self, rhs: bigint) -> bigint throws never {
        self + rhs
    }
}

implement Subtract<bigint> for int {
    type Output = bigint;
    function sub(self, rhs: bigint) -> bigint throws never {
        self - rhs
    }
}

implement Multiply<bigint> for int {
    type Output = bigint;
    function mul(self, rhs: bigint) -> bigint throws never {
        self * rhs
    }
}

implement Divide<bigint> for int {
    type Output = bigint;
    function div(self, rhs: bigint) -> bigint throws never {
        self / rhs
    }
}

implement Remainder<bigint> for int {
    type Output = bigint;
    function rem(self, rhs: bigint) -> bigint throws never {
        self % rhs
    }
}

//baml:dispatches add sub mul div rem bit_and bit_or bit_xor shl shr
//baml:trust_me_bro
function __dispatch_binary(op_tag: int, a: unknown, b: unknown) -> unknown throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call dispatch_binary_op(copy _1, copy _2, copy _3) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}
