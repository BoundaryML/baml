function f(a: Outer) -> int {
    own x = a.upcast<Show>(/* inside */).show();
    own y = a.upcast<Show> /* before */ ().show();
    own z = a.upcast<Show>() /* after */ .show();
    own w = a.upcast<Show>( // line
    ).show();
    x
}
