// `()` is another spelling of `null`, the unit type and its value.
//
// It lowers to `null` in type, expression and pattern position, so it
// mixes freely with `void` and `null` and renders as `null`.
function g() -> () throws never {
    ()
}

function h() -> void throws never {
    g()
}

function f(x: int | ()) -> int throws never {
    let v: () = null;
     // ^ null
    let w = ();
     // ^ null
    match (x) {
        () => 0,
        let n: int => n,
    }
}
