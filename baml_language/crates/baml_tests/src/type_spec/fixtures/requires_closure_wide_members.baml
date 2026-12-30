// Every interface of a `requires` closure contributes its members, however
// many interfaces the closure has: lookup agrees with subtyping, which
// already lets `c` be used as an `RcRoot`.
interface RcRoot {
    function r(self) -> int throws never
}

interface Rc1 requires RcRoot {}
interface Rc2 {}
interface Rc3 {}
interface Rc4 {}
interface Rc5 {}
interface Rc6 {}
interface Rc7 {}
interface Rc8 {}
interface RcWide requires Rc1, Rc2, Rc3, Rc4, Rc5, Rc6, Rc7, Rc8 {}

function rc_view(c: RcWide) -> int throws never {
    let r: RcRoot = c;
    r.r()
}

function rc_bounded<T extends RcWide>(c: T) -> int throws never {
    let n = c.r();
     // ^ int
    n
}

function rc_existential(c: RcWide) -> int throws never {
    let n = c.r();
     // ^ int
    n
}
