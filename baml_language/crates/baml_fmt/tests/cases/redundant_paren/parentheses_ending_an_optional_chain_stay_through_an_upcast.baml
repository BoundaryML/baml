function f(a: Outer?) -> int? {
    own x = (a?.b.upcast<Show>().show()).v;
    own y = (a?.b.m<int>()).v;
    own z = (a?.b.upcast<Show>()[0]).v;
    own w = (a?.b).c;
    own kept = ((a?.b)).c;
    own bare = (a.b.upcast<Show>()).v;
    x
}
