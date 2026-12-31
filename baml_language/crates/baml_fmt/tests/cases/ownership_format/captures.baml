function f() -> int {
    own total = 0;
    each(xs, (x) -> |mut   total,own cart.items , |{ total += x });
    each(xs, (mut x, own y: int) -> int   |mut total| { total });
    each(xs, (c: Cart) -> Item lends {c} throws E |own cart| { c.items[0] });
    own task = spawn|own cart|{ cart.total };
    own named = spawn "sum" with limit(3) |mut a, own b| { a + b };
    each(xs, (x) -> // why
        |mut total| // these
        { total += x; total += 1; });
    each(xs, (x) -> |mut the_first_long_name, mut the_second_long_name, own the_third_long_name| { x });
    0
}
